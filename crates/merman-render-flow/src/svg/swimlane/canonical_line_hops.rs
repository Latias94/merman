//! Add line hops to the painted route without rebuilding its bends or terminals.

use super::*;
use crate::projection::FlowchartEdgeKey;
use crate::svg::render_input::FlowchartRenderEdge;
use kurbo::{Point, Vec2};
use merman_model::OperationPhase;
use merman_render_core::svg_edge_parity::line_hops::{
    LineHopConfig, LineHopCrossing, LineHopEdge, LineHopStyle, curve_supports_line_hops,
    find_edge_intersections_where,
};
use merman_render_core::{LayoutPoint, resources::OperationWorkMeter, svg_bounds::SvgPathBounds};
use std::{collections::TryReserveError, fmt, fmt::Write as _};
use svgtypes::{PathParser, PathSegment};

struct Command {
    offset: usize,
    end: Point,
    line: bool,
}

struct Shaft {
    commands: Vec<Command>,
    points: Vec<LayoutPoint>,
}

struct HoppedPath {
    data: String,
    bounds: Option<SvgPathBounds>,
}

impl Shaft {
    fn new(
        entry: &FlowchartEdgePathCacheEntry,
        work: &OperationWorkMeter,
        phase: OperationPhase,
    ) -> Result<Option<Self>> {
        let d = entry.geom.d.as_str();
        work.charge_work(d.len().div_ceil(64), phase)?;
        // The canonical writer spells out each absolute command. Keep its source offsets so
        // a jump can replace a line without reserializing any curves, arcs, or marker ends.
        let mut offsets =
            d.match_indices(|ch: char| ch.is_ascii_alphabetic() && !matches!(ch, 'e' | 'E'));
        let mut commands: Vec<Command> = Vec::new();
        for segment in PathParser::from(d) {
            work.charge_work(1, phase)?;
            let (Ok(segment), Some((offset, _))) = (segment, offsets.next()) else {
                return Ok(None);
            };
            let end = match segment {
                PathSegment::MoveTo { abs: true, x, y }
                | PathSegment::LineTo { abs: true, x, y }
                | PathSegment::CurveTo {
                    abs: true, x, y, ..
                }
                | PathSegment::EllipticalArc {
                    abs: true, x, y, ..
                }
                | PathSegment::Quadratic {
                    abs: true, x, y, ..
                } => Point::new(x, y),
                _ => return Ok(None),
            };
            let line = matches!(segment, PathSegment::LineTo { .. });
            if line
                && let [.., a, b] = commands.as_mut_slice()
                && b.line
                && same_axis_direction(b.end - a.end, end - b.end)
            {
                b.end = end;
            } else {
                commands.try_reserve(1).map_err(line_hop_allocation_error)?;
                commands.push(Command { offset, end, line });
            }
        }
        if offsets.next().is_some() || commands.len() < 2 {
            return Ok(None);
        }
        let offset = Vec2::new(entry.origin_x, entry.abs_top_transform);
        let mut points = Vec::new();
        work.charge_work(commands.len(), phase)?;
        points
            .try_reserve(commands.len())
            .map_err(line_hop_allocation_error)?;
        points.extend(commands.iter().map(|command| {
            let point = command.end + offset;
            LayoutPoint {
                x: point.x,
                y: point.y,
            }
        }));
        Ok(Some(Self { commands, points }))
    }

    fn is_axis_segment(&self, index: usize) -> bool {
        if !self.commands[index + 1].line {
            return false;
        }
        let (a, b) = (&self.points[index], &self.points[index + 1]);
        (a.x == b.x && a.y != b.y) || (a.x != b.x && a.y == b.y)
    }

    fn hopped_path(
        &self,
        original: &str,
        crossings: &mut [LineHopCrossing<'_>],
        config: LineHopConfig,
        base_svg_bytes: usize,
        work: &OperationWorkMeter,
        phase: OperationPhase,
    ) -> Result<Option<HoppedPath>> {
        let sorting_passes = crossings.len().checked_ilog2().unwrap_or(0) as usize + 1;
        work.charge_work(
            crossings
                .len()
                .checked_mul(sorting_passes)
                .and_then(|units| units.checked_add(self.commands.len()))
                .ok_or_else(|| work.arithmetic_overflow())?,
            phase,
        )?;
        crossings.sort_unstable_by(|left, right| {
            left.segment_index
                .cmp(&right.segment_index)
                .then_with(|| left.t.total_cmp(&right.t))
        });
        let mut remaining = &*crossings;
        let mut intervals = Vec::new();
        let mut output = String::new();
        let mut copied = 0;
        for (index, commands) in self.commands.windows(2).enumerate() {
            let count = remaining
                .iter()
                .take_while(|crossing| crossing.segment_index == index)
                .count();
            if count == 0 {
                continue;
            }
            let (crossings, tail) = remaining.split_at(count);
            remaining = tail;
            let start = commands[0].end;
            let command = &commands[1];
            let length = (command.end - start).hypot();
            fit_intervals(
                &mut intervals,
                length,
                crossings,
                config.jump_radius,
                work,
                phase,
            )?;
            if intervals.is_empty() {
                continue;
            }
            work.charge_work(intervals.len(), phase)?;
            append_path_part(
                &mut output,
                &original[copied..command.offset],
                base_svg_bytes,
                work,
                phase,
            )?;
            write_line_hops(
                &mut output,
                start,
                command.end,
                length,
                &intervals,
                config.jump_style,
                base_svg_bytes,
                work,
                phase,
            )?;
            append_command(
                &mut output,
                format_args!(
                    "L{},{}",
                    fmt_display(command.end.x),
                    fmt_display(command.end.y)
                ),
                base_svg_bytes,
                work,
                phase,
            )?;
            copied = self
                .commands
                .get(index + 2)
                .map_or(original.len(), |next| next.offset);
        }
        if copied == 0 {
            return Ok(None);
        }
        append_path_part(
            &mut output,
            &original[copied..],
            base_svg_bytes,
            work,
            phase,
        )?;
        work.charge_work(self.commands.len(), phase)?;
        let bounds = svg_path_bounds_from_d(&output);
        Ok(Some(HoppedPath {
            data: output,
            bounds,
        }))
    }
}

fn line_hop_allocation_error(_: TryReserveError) -> Error {
    Error::LayoutAllocationFailed {
        backend: "Swimlane canonical line hops",
    }
}

fn fit_intervals(
    intervals: &mut Vec<(f64, f64)>,
    length: f64,
    crossings: &[LineHopCrossing<'_>],
    radius: f64,
    work: &OperationWorkMeter,
    phase: OperationPhase,
) -> Result<()> {
    work.charge_work(crossings.len(), phase)?;
    intervals.clear();
    intervals
        .try_reserve(crossings.len())
        .map_err(line_hop_allocation_error)?;
    const MIN_USEFUL_RADIUS_RATIO: f64 = 0.6;
    const CORNER_JUMP_CLEARANCE: f64 = 2.0;
    let min_radius = radius * MIN_USEFUL_RADIUS_RATIO;
    for crossing in crossings {
        let center = crossing.t * length;
        let room = center.min(length - center) - CORNER_JUMP_CLEARANCE;
        let radius = radius.min(room);
        if radius >= min_radius {
            intervals.push((center, radius));
        }
    }
    work.charge_work(intervals.len(), phase)?;
    for index in 1..intervals.len() {
        let (before, after) = intervals.split_at_mut(index);
        let (first, second) = (&mut before[index - 1], &mut after[0]);
        let gap = second.0 - first.0;
        if first.1 + second.1 > gap {
            first.1 = first.1.min(gap / 2.0);
            second.1 = second.1.min(gap / 2.0);
        }
    }
    intervals.retain(|&(_, fitted)| fitted >= min_radius);
    Ok(())
}

#[derive(Default)]
struct CommandLength(usize);

impl fmt::Write for CommandLength {
    fn write_str(&mut self, source: &str) -> fmt::Result {
        self.0 = self.0.checked_add(source.len()).ok_or(fmt::Error)?;
        Ok(())
    }
}

fn append_command(
    out: &mut String,
    command: fmt::Arguments<'_>,
    base_svg_bytes: usize,
    work: &OperationWorkMeter,
    phase: OperationPhase,
) -> Result<()> {
    let mut len = CommandLength::default();
    len.write_fmt(command)
        .map_err(|_| work.arithmetic_overflow())?;
    // Charge both writing the added command and traversing it in `svg_path_bounds_from_d`.
    reserve_path_bytes(out, len.0, base_svg_bytes, 2, work, phase)?;
    out.write_fmt(command)
        .map_err(|_| work.arithmetic_overflow())?;
    Ok(())
}

fn append_path_part(
    out: &mut String,
    part: &str,
    base_svg_bytes: usize,
    work: &OperationWorkMeter,
    phase: OperationPhase,
) -> Result<()> {
    reserve_path_bytes(
        out,
        part.len(),
        base_svg_bytes,
        part.len().div_ceil(64),
        work,
        phase,
    )?;
    out.push_str(part);
    Ok(())
}

fn reserve_path_bytes(
    out: &mut String,
    bytes: usize,
    base_svg_bytes: usize,
    work_units: usize,
    work: &OperationWorkMeter,
    phase: OperationPhase,
) -> Result<()> {
    let current = base_svg_bytes
        .checked_add(out.len())
        .ok_or_else(|| work.arithmetic_overflow())?;
    work.check_svg_append(current, bytes)?;
    work.charge_work(work_units, phase)?;
    out.try_reserve(bytes).map_err(line_hop_allocation_error)?;
    Ok(())
}

pub(in crate::svg) fn apply_canonical_line_hops(
    cache: &mut FxHashMap<FlowchartEdgeKey, FlowchartEdgePathCacheEntry>,
    render_edges: &[FlowchartRenderEdge<'_>],
    ctx: &FlowchartRenderCtx<'_>,
    preserve_dash_mask_length: impl Fn(&FlowchartRenderEdge<'_>) -> bool,
) -> Result<()> {
    let Some(config) = super::line_hop_config(ctx.config, "swimlane") else {
        return Ok(());
    };
    if render_edges.len() < 2 {
        return Ok(());
    }
    let work = ctx.work_meter;
    let phase = super::super::paint::edge_paint_phase(ctx);
    work.charge_work(render_edges.len(), phase)?;
    let theme_sketch = super::super::paint::uses_theme_sketch(ctx);
    let mut shafts = Vec::new();
    for edge in render_edges {
        if edge.edge.visibility == merman_model::families::flowchart::FlowEdgeVisibility::Invisible
            || (theme_sketch && !super::super::paint::has_authored_curve(ctx, edge.key))
        {
            continue;
        }
        if let Some(entry) = cache.get(&edge.key)
            && let Some(shaft) = Shaft::new(entry, work, phase)?
        {
            let index = shafts.len();
            let mut id = String::new();
            id.try_reserve(index.checked_ilog10().unwrap_or(0) as usize + 1)
                .map_err(line_hop_allocation_error)?;
            write!(id, "{index}").map_err(|_| work.arithmetic_overflow())?;
            shafts.try_reserve(1).map_err(line_hop_allocation_error)?;
            shafts.push((edge, id, shaft));
        }
    }
    work.charge_work(shafts.len(), phase)?;
    let mut edges = Vec::new();
    edges
        .try_reserve(shafts.len())
        .map_err(line_hop_allocation_error)?;
    edges.extend(shafts.iter().map(|(_, id, shaft)| LineHopEdge {
        id,
        points: &shaft.points,
        curve: None,
        arrow_type_start: None,
        arrow_type_end: None,
    }));
    let crossings = find_edge_intersections_where(&edges, work, |edge, segment| {
        shafts[edge].2.is_axis_segment(segment)
    })?;
    if crossings.is_empty() {
        return Ok(());
    }
    work.charge_work(shafts.len(), phase)?;
    let mut by_edge = Vec::new();
    by_edge
        .try_reserve(shafts.len())
        .map_err(line_hop_allocation_error)?;
    by_edge.resize_with(shafts.len(), Vec::new);
    for crossing in crossings {
        work.charge_work(1, phase)?;
        let jumps = crossing
            .jump_edge_id
            .parse::<usize>()
            .ok()
            .and_then(|index| by_edge.get_mut(index))
            .ok_or_else(|| Error::InvalidModel {
                message: "Swimlane line hop refers to an unknown shaft".into(),
            })?;
        jumps.try_reserve(1).map_err(line_hop_allocation_error)?;
        jumps.push(crossing);
    }
    let mut accumulated_svg_bytes = 0usize;
    for ((edge, _, shaft), crossings) in shafts.iter().zip(&mut by_edge) {
        if crossings.is_empty() || !curve_supports_line_hops(edge.edge.interpolate.as_deref()) {
            continue;
        }
        if let Some(entry) = cache.get_mut(&edge.key)
            && let Some(path) = shaft.hopped_path(
                &entry.geom.d,
                crossings,
                config,
                accumulated_svg_bytes,
                work,
                phase,
            )?
        {
            accumulated_svg_bytes = accumulated_svg_bytes
                .checked_add(path.data.len())
                .ok_or_else(|| work.arithmetic_overflow())?;
            if preserve_dash_mask_length(edge) {
                if entry.geom.neo_length.is_none() {
                    work.charge_work(shaft.commands.len(), phase)?;
                }
                entry.geom.pre_hop_dash_mask_length = entry.geom.centerline_length();
            }
            entry.geom.d = path.data;
            entry.geom.neo_length = None;
            entry.geom.pb = path.bounds;
            entry.geom.line_hop_applied = true;
        }
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn canonical_line_hops_charge_path_growth_and_new_bounds() {
    use merman_render_core::resources::{RenderResourcePolicy, ResourceLimitId};

    let original = "M0,0L80,0Q90,0 90,10";
    let shaft = Shaft {
        commands: vec![
            Command {
                offset: 0,
                end: Point::ORIGIN,
                line: false,
            },
            Command {
                offset: 4,
                end: Point::new(80.0, 0.0),
                line: true,
            },
            Command {
                offset: 9,
                end: Point::new(90.0, 10.0),
                line: false,
            },
        ],
        points: Vec::new(),
    };
    let work_meter = |limit| {
        OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, limit)
                .unwrap(),
        )
    };
    let svg_meter = |limit| {
        OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxSvgBytes, limit)
                .unwrap(),
        )
    };
    let rewrite = |work: &OperationWorkMeter| {
        shaft.hopped_path(
            original,
            &mut [LineHopCrossing {
                jump_edge_id: "0",
                other_edge_id: "1",
                segment_index: 0,
                t: 0.5,
                point: LayoutPoint { x: 40.0, y: 0.0 },
            }],
            LineHopConfig {
                jump_radius: 6.0,
                jump_style: LineHopStyle::Arc,
            },
            0,
            work,
            OperationPhase::Emit,
        )
    };
    let ample = work_meter(1000);
    let path = rewrite(&ample).unwrap().unwrap();
    assert!(path.data.starts_with("M0,0L34,0C"));
    assert!(path.data.ends_with("L80,0Q90,0 90,10"));
    assert_eq!(path.bounds.unwrap().min_y, -6.0);

    // 1 crossing sort + 3 commands walk + 3 interval/crossing units
    // + 4 added commands * 2 (write + bounds) + 2 copied slices + 3 original commands bounds rescan
    assert_eq!(
        ample.used(),
        2 * shaft.commands.len() + 14,
        "command writing and bounds traversal both cost work"
    );

    let mut output = String::new();
    let Err(Error::ResourceLimitExceeded(_)) = append_command(
        &mut output,
        format_args!("L123,456"),
        0,
        &work_meter(1),
        OperationPhase::Emit,
    ) else {
        panic!("new command work and its bounds traversal must be charged before reserving");
    };
    assert_eq!(output.capacity(), 0);

    let Err(Error::ResourceLimitExceeded(error)) = rewrite(&svg_meter(path.data.len() - 1)) else {
        panic!("rewritten hop path exceeding max_svg_bytes must fail before allocating");
    };
    assert_eq!(error.limit, "max_svg_bytes");
}

fn same_axis_direction(a: Vec2, b: Vec2) -> bool {
    ((a.x == 0.0 && b.x == 0.0) || (a.y == 0.0 && b.y == 0.0)) && a.dot(b) > 0.0
}

#[allow(clippy::too_many_arguments)]
fn write_line_hops(
    out: &mut String,
    start: Point,
    end: Point,
    length: f64,
    intervals: &[(f64, f64)],
    style: LineHopStyle,
    base_svg_bytes: usize,
    work: &OperationWorkMeter,
    phase: OperationPhase,
) -> Result<()> {
    let delta = end - start;
    let unit = delta / length;
    let normal = if delta.x == 0.0 {
        Vec2::new(1.0, 0.0)
    } else {
        Vec2::new(0.0, -1.0)
    };
    for &(center, radius) in intervals {
        let before = start + unit * (center - radius);
        let after = start + unit * (center + radius);
        append_command(
            out,
            format_args!("L{},{}", fmt_display(before.x), fmt_display(before.y)),
            base_svg_bytes,
            work,
            phase,
        )?;
        match style {
            LineHopStyle::Arc => {
                let peak = start + unit * center + normal * radius;
                let handle = unit * (radius / 2.0);
                for (first, second, end) in [
                    (before + handle, peak - handle, peak),
                    (peak + handle, after - handle, after),
                ] {
                    append_command(
                        out,
                        format_args!(
                            "C{},{} {},{} {},{}",
                            fmt_display(first.x),
                            fmt_display(first.y),
                            fmt_display(second.x),
                            fmt_display(second.y),
                            fmt_display(end.x),
                            fmt_display(end.y),
                        ),
                        base_svg_bytes,
                        work,
                        phase,
                    )?;
                }
            }
            LineHopStyle::Gap => {
                append_command(
                    out,
                    format_args!("M{},{}", fmt_display(after.x), fmt_display(after.y)),
                    base_svg_bytes,
                    work,
                    phase,
                )?;
            }
        }
    }
    Ok(())
}
