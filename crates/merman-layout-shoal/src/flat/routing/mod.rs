//! Route between occupied bands in canonical Down coordinates.

mod compact;
pub(super) mod corridors;
pub(super) mod decision;
mod emit;
mod fanout;
pub(super) mod simple_fan;

use super::ports::SidePort;
use super::{Component, Drawing, Expanded, acyclic::Orientation};
use crate::scratch::capacity_bytes;
use crate::work::{LayoutResult, Work};
use crate::{
    Graph, LayoutError, MIN_MARKER_LEAD as LEAD, Options, RoutingStyle, WorkError,
    steep_sweep_run_limit,
};
pub(super) use compact::compact_ranks;
use corridors::{TrackScratch, bands, collect_pieces, place_bands, sweep_clearance};
use emit::emit_routes;
use fanout::{EndRoom, ParallelFan, seat_ports};

const PRECISION: LayoutError = LayoutError::Precision("route exceeds coordinate precision");

fn finite(value: f64) -> LayoutResult<f64> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(WorkError::ArithmeticOverflow.into())
    }
}

pub(super) fn advance(start: f64, distance: f64) -> LayoutResult<f64> {
    let end = finite(start + distance)?;
    if distance > 0.0 && end <= start {
        return Err(PRECISION);
    }
    if end - start < distance {
        finite(end.next_up())
    } else {
        Ok(end)
    }
}

fn runway_roundoff(start: f64, end: f64) -> f64 {
    // The tips, marker trims, and runway knees round independently.
    16.0 * f64::EPSILON * start.abs().max(end.abs()).max(1.0)
}

#[derive(Debug, Default)]
struct Band {
    logical: u64,
    height: f64,
    top: f64,
    bottom: f64,
    has_node: bool,
    has_compound_seam: bool,
    leaves: bool,
    arrives: bool,
    label_directions: u8,
    label_count: usize,
    inserted_label_tier: bool,
    optical_shift: f64,
    face_separation: f64,
}

#[derive(Clone, Copy, Debug, Default)]
struct Span {
    from: f64,
    to: f64,
}

impl Span {
    fn lo(self) -> f64 {
        self.from.min(self.to)
    }
    fn hi(self) -> f64 {
        self.from.max(self.to)
    }
    fn width(self) -> f64 {
        self.hi() - self.lo()
    }
    fn contains(self, x: f64) -> bool {
        self.lo() <= x && x <= self.hi()
    }
    #[cfg(test)]
    fn mates(self, other: Self) -> bool {
        self.from == other.from || self.to == other.to
    }
    #[cfg(test)]
    fn clashes(self, other: Self) -> bool {
        !self.mates(other) && self.lo().max(other.lo()) < self.hi().min(other.hi())
    }
    fn crossings_above(self, other: Self) -> u8 {
        u8::from(other.contains(self.to)) + u8::from(self.contains(other.from))
    }
    fn hull(self, other: Self) -> Self {
        Self {
            from: self.lo().min(other.lo()),
            to: self.hi().max(other.hi()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Track {
    Row(usize),
    Shelf { offset: f64, previous: f64 },
    Sweep { after: f64, before: f64 },
    SmoothSweep,
}

#[derive(Debug, Default)]
struct Piece {
    span: Span,
    occupied: Span,
    leads: [f64; 2],
    marked: [bool; 2],
    coalesced: [bool; 2],
    reversed: bool,
    horizon: Option<usize>,
    keep_landing_runway: bool,
    lower: usize,
    parallel: Option<(u32, u32)>,
    track: Option<Track>,
}

impl Piece {
    fn shares_curved_fan_with(&self, other: &Self) -> bool {
        self.reversed == other.reversed
            && (self.span.from == other.span.from || self.span.to == other.span.to)
    }

    fn clashes_curved_with(&self, other: &Self, crossbar_run: f64) -> bool {
        if self.span.lo().max(other.span.lo()) >= self.span.hi().min(other.span.hi()) {
            return false;
        }
        if !self.shares_curved_fan_with(other) {
            return true;
        }
        // Same-direction fan mates sharing a marked or coalesced contact stay single-cubic
        // sweeps outside the painter's rounded-crossbar range (keeping large fans at ~1 cubic
        // per edge), but collide when both would be converted into centered crossbars at paint
        // time on the same horizontal level.
        !self.shares_track_with(other)
            && crossbar_run < steep_sweep_run_limit(self.span.width())
            && crossbar_run < steep_sweep_run_limit(other.span.width())
    }

    fn shares_track_with(&self, other: &Self) -> bool {
        if self.reversed != other.reversed {
            return false;
        }
        let shared_from = self.span.from == other.span.from
            && !self.marked[0]
            && !other.marked[0]
            && !self.coalesced[0]
            && !other.coalesced[0];
        let shared_to = self.span.to == other.span.to
            && !self.marked[1]
            && !other.marked[1]
            && !self.coalesced[1]
            && !other.coalesced[1];
        shared_from || shared_to
    }

    fn clashes_with(&self, other: &Self) -> bool {
        !self.shares_track_with(other)
            && self.span.lo().max(other.span.lo()) < self.span.hi().min(other.span.hi())
    }
}

#[derive(Debug, Default)]
struct Gap {
    pieces: std::ops::Range<usize>,
    cursor: usize,
    upper_guard: f64,
    lower_guard: f64,
    marker_half_width: f64,
    has_end_labels: bool,
    active: bool,
    allow_local_sweeps: bool,
    upper_free_band: bool,
    lower_free_band: bool,
    minimum: f64,
    height: f64,
    tracks: usize,
    zero_edge_pitch: Option<f64>,
}

#[derive(Debug, Default)]
pub(super) struct RoutingScratch {
    bands: Vec<Band>,
    index: Vec<usize>,
    ends: Vec<[EndRoom; 2]>,
    delta: Vec<[i64; 2]>,
    rooms: Vec<Option<(f64, f64)>>,
    grading: GapScratch,
    gaps: Vec<Gap>,
    pieces: Vec<Piece>,
    pub(super) needs_final_clearance: bool,
}

#[derive(Debug, Default)]
struct GapScratch {
    ids: Vec<usize>,
    tracks: TrackScratch,
    levels: Vec<corridors::CurveLevel>,
    curves: corridors::CurveScratch,
    cluster_pairs: Vec<(u32, u32)>,
    kept_remap: Vec<u32>,
}

crate::scratch::retention_weights! {
    RoutingScratch => 560,
    Gap => 96,
    Band => 64,
    EndRoom => 64,
    Piece => 128,
}

impl RoutingScratch {
    pub(super) fn retained_bytes(&self) -> usize {
        capacity_bytes(&self.bands)
            + capacity_bytes(&self.index)
            + capacity_bytes(&self.ends)
            + capacity_bytes(&self.delta)
            + capacity_bytes(&self.rooms)
            + capacity_bytes(&self.gaps)
            + capacity_bytes(&self.grading.ids)
            + capacity_bytes(&self.grading.levels)
            + capacity_bytes(&self.grading.cluster_pairs)
            + capacity_bytes(&self.grading.kept_remap)
            + self.grading.curves.retained_bytes()
            + self.grading.tracks.retained_bytes()
            + capacity_bytes(&self.pieces)
    }
}

struct RankedComponent<'a> {
    component: &'a Component,
    expanded: &'a Expanded,
    orientation: &'a Orientation,
    side_ports: &'a [[Option<SidePort>; 2]],
    direct_offsets: &'a [Option<[f64; 2]>],
    parallel_fans: &'a [[Option<ParallelFan>; 2]],
    coalesced_segments: &'a [[bool; 2]],
}

#[cfg(test)]
pub(super) fn route(
    g: &Expanded,
    c: &Component,
    orientation: &Orientation,
    graph: &Graph,
    options: &Options,
    x: &[f64],
    work: &mut Work<'_>,
) -> LayoutResult<Drawing> {
    let ranked = RankedComponent {
        component: c,
        expanded: g,
        orientation,
        side_ports: &[],
        direct_offsets: &[],
        parallel_fans: &[],
        coalesced_segments: &[],
    };
    route_ranked(
        ranked,
        graph,
        options,
        x,
        &mut RoutingScratch::default(),
        work,
    )
    .map(|(drawing, _)| drawing)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn route_with_label_gaps(
    g: &mut Expanded,
    c: &Component,
    orientation: &Orientation,
    graph: &Graph,
    options: &Options,
    x: &mut [f64],
    columns: Option<super::Columns<'_>>,
    work: &mut Work<'_>,
) -> LayoutResult<(Drawing, Vec<[f64; 2]>)> {
    let ports = seat_ports(g, c, orientation, graph, options, x, columns, work)?;
    // One fallibly allocated workspace shared by successive components and leaf probes.
    let mut scratch = std::mem::take(&mut g.routing_scratch);
    if scratch.is_empty() {
        crate::scratch::clear_reserve(&mut scratch, 1)?;
        scratch.push(RoutingScratch::default());
    }
    let ranked = RankedComponent {
        component: c,
        expanded: g,
        orientation,
        side_ports: &ports.side,
        direct_offsets: &ports.direct,
        parallel_fans: &ports.fans,
        coalesced_segments: &ports.coalesced,
    };
    let result = route_ranked(ranked, graph, options, x, &mut scratch[0], work);
    g.routing_scratch = scratch;
    result
}

fn route_ranked(
    ranked: RankedComponent<'_>,
    graph: &Graph,
    options: &Options,
    x: &[f64],
    scratch: &mut RoutingScratch,
    work: &mut Work<'_>,
) -> LayoutResult<(Drawing, Vec<[f64; 2]>)> {
    work.check()?;
    let g = ranked.expanded;
    if g.keep.len() != g.rank.len() || x.len() != g.rank.len() {
        return Err(LayoutError::InvalidInput("incomplete refined vertices"));
    }
    bands(
        g,
        ranked.component,
        &mut scratch.bands,
        &mut scratch.index,
        work,
    )?;
    collect_pieces(&ranked, graph, options, x, scratch, work)?;
    place_bands(
        &mut scratch.bands,
        (&mut scratch.gaps, &mut scratch.pieces),
        options,
        &mut scratch.grading,
        work,
    )?;
    let ranked_curves = options.routing == RoutingStyle::Curved && !g.direct.contains(&true);
    let clearance = if ranked_curves {
        sweep_clearance(
            g,
            ranked.component,
            options,
            x,
            &scratch.index,
            &mut scratch.rooms,
            work,
        )?;
        scratch.rooms.as_slice()
    } else {
        &[]
    };
    let (drawing, label_gaps, needs_final_clearance) = emit_routes(
        &ranked,
        graph,
        options,
        x,
        (&mut scratch.gaps, &mut scratch.pieces),
        clearance,
        &mut scratch.bands,
        &scratch.index,
        work,
    )?;
    scratch.needs_final_clearance = needs_final_clearance;
    Ok((drawing, label_gaps))
}

#[cfg(test)]
mod tests;
