//! The ordinary adjacent-gap router with only the data needed for a two-rank fan.

use super::super::route_scene::ShaftEnvelope;
use super::corridors::sweep_clearance_margin;
use super::emit::{draw_piece, knot};
use super::{Band, Gap, Piece, Span, advance};
use crate::work::{LayoutResult, Work, reserved};
use crate::{Axis, Graph, Options, RoutePoint};

// Track grading has pairwise cases. Above this bound we only use the existing dense
// sweep branch, which bypasses those cases once its offset count exceeds the cap.
const MAX_GRADED_FAN: usize = 32;

pub(in crate::flat) struct FanGap {
    gap: Gap,
    pieces: Vec<Piece>,
    upper: Band,
    lower: Band,
}

impl FanGap {
    pub(in crate::flat) fn new(
        graph: &Graph,
        contacts: &[[f64; 2]],
        heights: [f64; 2],
        hub_end: usize,
        options: &Options,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Self>> {
        let count = contacts.len();
        work.charge(count)?;
        let mut pieces = reserved(count)?;
        let mut guards = [0.0_f64; 2];
        let mut offsets = 0;
        for (&[from, to], spec) in contacts.iter().zip(&graph.edges) {
            work.visit(1)?;
            let leads = spec.sweep_runways();
            let marked = [spec.start_marker, spec.end_marker]
                .map(|marker| marker.width > 0.0 && marker.length > 0.0);
            for (guard, lead) in guards.iter_mut().zip(leads) {
                *guard = guard.max(lead);
            }
            offsets += usize::from(from != to);
            let span = Span { from, to };
            let mut coalesced = [false; 2];
            coalesced[hub_end] = true;
            pieces.push(Piece {
                span,
                occupied: span,
                leads,
                marked,
                coalesced,
                ..Piece::default()
            });
        }
        if offsets > MAX_GRADED_FAN && offsets <= options.caps.max_weighed_gap_pieces {
            return Ok(None);
        }
        let mut gap = Gap {
            pieces: 0..count,
            height: options.spacing.rank,
            active: true,
            allow_local_sweeps: true,
            upper_guard: guards[0],
            lower_guard: guards[1],
            ..Gap::default()
        };
        gap.grade(
            &mut pieces,
            options,
            &mut super::GapScratch::default(),
            work,
        )?;
        let top = gap.place_after(heights[0], options, work)?;
        Ok(Some(Self {
            gap,
            pieces,
            upper: Band {
                bottom: heights[0],
                ..Default::default()
            },
            lower: Band {
                top,
                bottom: advance(top, heights[1])?,
                ..Default::default()
            },
        }))
    }

    pub(in crate::flat) fn lower_top(&self) -> f64 {
        self.lower.top
    }

    pub(in crate::flat) fn lower_bottom(&self) -> f64 {
        self.lower.bottom
    }

    pub(in crate::flat) fn route(
        &self,
        edge: usize,
        points: &mut Vec<RoutePoint>,
        options: &Options,
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let piece = &self.pieces[edge];
        points.clear();
        points.push(RoutePoint::new(
            piece.span.from,
            self.upper.bottom,
            Axis::Vertical,
        ));
        draw_piece(
            points,
            (piece, &self.pieces),
            &self.upper,
            &self.lower,
            &self.gap,
            options,
            work,
        )?;
        knot(
            points,
            RoutePoint::new(piece.span.to, self.lower.top, Axis::Vertical),
        );
        Ok(())
    }

    pub(in crate::flat) fn clearance(
        &self,
        edge: usize,
        points: &[RoutePoint],
        separation: f64,
        runways: [f64; 2],
        options: &Options,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<(ShaftEnvelope, f64)>> {
        if self.pieces[edge].track.is_some() {
            return Ok(None);
        }
        let faces = [self.upper.bottom, self.lower.top];
        let retained = if options.compact_ranks {
            0.99 * options.spacing.edge
        } else {
            f64::INFINITY
        };
        let radius = sweep_clearance_margin(points, separation, faces, runways).min(retained);
        if radius <= 0.0 {
            return Ok(None);
        }
        let Some(shaft) = ShaftEnvelope::new(points, runways, work)? else {
            return Ok(None);
        };
        let radius = shaft.limit_crossbar_at_ranks(faces, separation, radius, work)?;
        Ok(Some((shaft, radius)))
    }
}
