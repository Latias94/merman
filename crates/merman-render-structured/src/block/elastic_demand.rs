//! Measure occupied tracks and pack the captions that can share a horizontal band.

use std::{cmp::Reverse, collections::BinaryHeap};

use super::{Axis, OperationWorkMeter, Result, allocation_failed, search_work, try_vec};

#[derive(Clone, Copy)]
pub(super) struct HorizontalRun {
    window: [f64; 2],
    movable: bool,
}

impl HorizontalRun {
    pub(super) fn new([a, b]: [f64; 2], movable: bool) -> Self {
        Self {
            window: [a.min(b), a.max(b)],
            movable,
        }
    }

    fn caption_window(self, width: f64) -> [f64; 2] {
        let [start, end] = self.window;
        if self.movable && end - start >= width {
            self.window
        } else {
            let center = start.midpoint(end);
            [center - width / 2.0, center + width / 2.0]
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Caption {
    pub(super) length: f64,
    pub(super) cross_size: f64,
}

pub(super) struct GapUse {
    pub(super) across: [u64; 2],
    pub(super) horizontal: Option<HorizontalRun>,
    pub(super) room: f64,
    pub(super) needs_room: bool,
    pub(super) caption: Option<Caption>,
    pub(super) runway: f64,
    pub(super) minimum: f64,
    pub(super) pitch: f64,
    pub(super) shared_gutter_minimum: f64,
}

pub(super) fn required_extra(
    axis: Axis,
    uses: &mut [GapUse],
    native_clearance: Option<f64>,
    work: &OperationWorkMeter,
) -> Result<f64> {
    let Some(clearance) = native_clearance else {
        return classic_extra(uses, work);
    };
    let mut spans = try_vec(uses.len().saturating_mul(2))?;
    match axis {
        Axis::Row => pack_horizontal(uses, clearance, &mut spans, work)?,
        Axis::Column => {
            work.charge(uses.len())?;
            for (index, usage) in uses.iter().enumerate() {
                let thickness = usage.caption.map_or(usage.pitch, |caption| {
                    usage.pitch.max(caption.cross_size + clearance)
                });
                spans.push(Span {
                    across: usage.across,
                    thickness,
                    track: Some(index),
                });
            }
        }
    }
    native_extra(uses, &mut spans, work)
}

#[derive(Clone, Copy)]
struct Span {
    across: [u64; 2],
    thickness: f64,
    track: Option<usize>,
}

pub(super) fn drawing_key(value: f64) -> u64 {
    let bits = value.to_bits();
    if value < 0.0 { !bits } else { bits | (1 << 63) }
}

fn pack_horizontal(
    uses: &[GapUse],
    clearance: f64,
    spans: &mut Vec<Span>,
    work: &OperationWorkMeter,
) -> Result<()> {
    work.charge(uses.len())?;
    let mut captions = try_vec(uses.len())?;
    for (track, usage) in uses.iter().enumerate() {
        let Some(run) = usage.horizontal else {
            continue;
        };
        if let Some(caption) = usage.caption {
            let width = caption.length + clearance;
            let window = run.caption_window(width);
            captions.push((track, window, width));
        } else {
            push_track(spans, track, run.window, usage.pitch);
        }
    }
    work.charge(captions.len().saturating_mul(search_work(captions.len())))?;
    // Seat tighter right-hand deadlines first. Authored order breaks equal deadlines.
    captions.sort_unstable_by_key(|&(track, window, _)| (drawing_key(window[1]), track));
    let mut occupied = try_vec(captions.len())?;
    for (track, window, width) in captions {
        let usage = &uses[track];
        let run = usage
            .horizontal
            .expect("row tracks have drawing coordinates");
        let seat = seat_caption(window, width, &mut occupied, work)?;
        let across = [run.window[0].min(seat[0]), run.window[1].max(seat[1])];
        push_track(spans, track, across, usage.pitch);
        // A caption only thickens its track over the X span of the inflated box.
        let extra = usage
            .caption
            .map_or(0.0, |caption| caption.cross_size + clearance - usage.pitch);
        if extra > 0.0 {
            spans.push(Span {
                across: seat.map(drawing_key),
                thickness: extra,
                track: None,
            });
        }
    }
    Ok(())
}

fn push_track(spans: &mut Vec<Span>, track: usize, [start, end]: [f64; 2], pitch: f64) {
    spans.push(Span {
        across: [start - pitch / 2.0, end + pitch / 2.0].map(drawing_key),
        thickness: pitch,
        track: Some(track),
    });
}

fn seat_caption(
    [lo, hi]: [f64; 2],
    width: f64,
    occupied: &mut Vec<[f64; 2]>,
    work: &OperationWorkMeter,
) -> Result<[f64; 2]> {
    work.charge(search_work(occupied.len()))?;
    let mut start = lo;
    let first = occupied.partition_point(|span| span[1] <= lo);
    for &[left, right] in &occupied[first..] {
        work.charge(1)?;
        if start + width <= left {
            break;
        }
        start = right;
        if start + width > hi {
            // Every seat in this window conflicts. Keep the caption near the middle
            // of its run and let the height sweep account for the local overlap.
            start = lo + ((hi - lo - width) / 2.0).max(0.0);
            break;
        }
    }
    let seat = [start, start + width];
    work.charge(2 * search_work(occupied.len()))?;
    let first = occupied.partition_point(|span| span[1] < seat[0]);
    let end = occupied.partition_point(|span| span[0] <= seat[1]);
    work.charge(1 + occupied.len() - first)?;
    if first < end {
        occupied[first] = [
            occupied[first][0].min(seat[0]),
            occupied[end - 1][1].max(seat[1]),
        ];
        occupied.drain(first + 1..end);
    } else {
        occupied.insert(first, seat);
    }
    Ok(seat)
}

fn native_extra(uses: &[GapUse], spans: &mut [Span], work: &OperationWorkMeter) -> Result<f64> {
    work.charge(spans.len())?;
    if !spans.is_sorted_by_key(|span| span.across) {
        work.charge(spans.len().saturating_mul(search_work(spans.len())))?;
        spans.sort_unstable_by_key(|span| span.across);
    }
    let mut active = BinaryHeap::<Reverse<(u64, usize)>>::new();
    active.try_reserve(spans.len()).map_err(allocation_failed)?;
    let mut needed: f64 = 0.0;
    let mut band = BandDemand::default();
    let mut thickness = 0.0;
    let mut tracks = 0;
    for (index, span) in spans.iter().enumerate() {
        work.charge(search_work(active.len() + 1))?;
        let [start, end] = span.across;
        let mut adjoining = 0.0_f64;
        while let Some(&Reverse((end, previous))) = active.peek()
            && end <= start
        {
            work.charge(search_work(active.len()))?;
            active.pop();
            if end == start
                && let Some(track) = spans[previous].track
            {
                // A diagonal enters or leaves through its neighboring row band.
                // Tracks reaching the same seam may overlap there.
                adjoining = adjoining.max(uses[track].shared_gutter_minimum);
            }
            thickness -= spans[previous].thickness;
            tracks -= usize::from(spans[previous].track.is_some());
        }
        if active.is_empty() {
            needed = needed.max(band.extra());
            band = BandDemand::default();
            thickness = 0.0;
        }
        active.push(Reverse((end, index)));
        thickness += span.thickness;
        if let Some(track) = span.track {
            tracks += 1;
            let usage = &uses[track];
            band.room = band.room.min(usage.room);
            band.runway = band.runway.max(usage.runway);
            band.minimum = band.minimum.max(usage.minimum);
            if usage.shared_gutter_minimum > 0.0 && adjoining > 0.0 {
                band.minimum = band.minimum.max(adjoining.max(usage.shared_gutter_minimum));
            }
            band.shared_gutter_minimum =
                band.shared_gutter_minimum.max(usage.shared_gutter_minimum);
            if tracks > 1 {
                band.minimum = band.minimum.max(band.shared_gutter_minimum);
            }
            band.needs_room |= usage.needs_room || tracks > 1;
        }
        band.thickness = band.thickness.max(thickness);
    }
    Ok(needed.max(band.extra()))
}

struct BandDemand {
    room: f64,
    thickness: f64,
    runway: f64,
    minimum: f64,
    shared_gutter_minimum: f64,
    needs_room: bool,
}

impl Default for BandDemand {
    fn default() -> Self {
        Self {
            room: f64::INFINITY,
            thickness: 0.0,
            runway: 0.0,
            minimum: 0.0,
            shared_gutter_minimum: 0.0,
            needs_room: false,
        }
    }
}

impl BandDemand {
    fn extra(&self) -> f64 {
        if self.needs_room {
            (self.thickness + self.runway).max(self.minimum) - self.room
        } else {
            0.0
        }
    }
}

// Explicit Classic Shoal uses the historical grid and marker spacing.
fn classic_extra(uses: &mut [GapUse], work: &OperationWorkMeter) -> Result<f64> {
    work.charge(uses.len().saturating_mul(search_work(uses.len())))?;
    uses.sort_unstable_by_key(|usage| usage.across);
    let mut active = BinaryHeap::<Reverse<(u64, usize)>>::new();
    active.try_reserve(uses.len()).map_err(allocation_failed)?;
    let mut needed: f64 = 0.0;
    let mut tracks = 0;
    let mut room = f64::INFINITY;
    let mut caption: f64 = 0.0;
    let mut active_caption = 0.0;
    let mut runway: f64 = 0.0;
    let mut pitch: f64 = 0.0;
    let mut needs_room = false;
    for (index, usage) in uses.iter().enumerate() {
        work.charge(search_work(active.len() + 1))?;
        let [start, end] = usage.across;
        while let Some(&Reverse((end, previous))) = active.peek()
            && end <= start
        {
            work.charge(search_work(active.len()))?;
            active.pop();
            active_caption -= uses[previous].caption.map_or(0.0, |label| label.cross_size);
        }
        if active.is_empty() {
            if needs_room || tracks > 1 {
                needed = needed.max(caption + runway + tracks as f64 * pitch - room);
            }
            tracks = 0;
            room = f64::INFINITY;
            caption = 0.0;
            active_caption = 0.0;
            runway = 0.0;
            pitch = 0.0;
            needs_room = false;
        }
        active.push(Reverse((end, index)));
        tracks = tracks.max(active.len());
        room = room.min(usage.room);
        active_caption += usage.caption.map_or(0.0, |label| label.cross_size);
        caption = caption.max(active_caption);
        runway = runway.max(usage.runway);
        pitch = pitch.max(usage.pitch);
        needs_room |= usage.needs_room;
    }
    if needs_room || tracks > 1 {
        needed = needed.max(caption + runway + tracks as f64 * pitch - room);
    }
    Ok(needed)
}
