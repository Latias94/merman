//! Assign movable seats without using space already occupied by authored contacts.

use super::*;

struct Range {
    limits: [f64; 2],
    after: usize,
}

pub(super) struct FreeSlots {
    ranges: Vec<Range>,
    cursor: usize,
    remaining: usize,
    pitch: f64,
}

impl FreeSlots {
    pub(super) fn new(
        face: [f64; 2],
        title: Option<(f64, f64)>,
        mut fixed: Vec<f64>,
        count: usize,
        pitch: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        work.charge_sort(fixed.len())?;
        fixed.sort_unstable_by(f64::total_cmp);
        work.check()?;
        let capacity = fixed
            .len()
            .checked_add(2)
            .ok_or(WorkError::ArithmeticOverflow)?;
        let mut slots = Self {
            ranges: reserve_batch(capacity, work)?,
            cursor: 0,
            remaining: count,
            pitch: pitch.max(SNAP_EPS),
        };
        if !slots.partition(face, title, &fixed, work)? {
            slots.pitch = 0.0;
            let zero_pitch_fits = slots.partition(face, title, &fixed, work)?;
            work.visit(slots.ranges.len())?;
            let widest = slots
                .ranges
                .iter()
                .map(|range| range.limits[1] - range.limits[0])
                .fold(0.0, f64::max);
            if widest > 0.0 {
                slots.pitch = widest / (count as f64 + 2.0);
                if !slots.partition(face, title, &fixed, work)? {
                    return Err(PRECISION);
                }
            } else if !zero_pitch_fits {
                return Err(LayoutError::Unroutable(
                    "no free seat on fixed grid port face",
                ));
            }
        }
        Ok(slots)
    }

    fn partition(
        &mut self,
        [mut lower, upper]: [f64; 2],
        title: Option<(f64, f64)>,
        fixed: &[f64],
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        self.ranges.clear();
        let mut include = |lo: f64, hi: f64| {
            let mut append = |lo, hi| {
                if lo <= hi {
                    self.ranges.push(Range {
                        limits: [lo, hi],
                        after: 0,
                    });
                }
            };
            if let Some((left, right)) = title {
                append(lo, hi.min(left));
                append(lo.max(right), hi);
            } else {
                append(lo, hi);
            }
        };
        let pitch = self.pitch;
        for &at in fixed {
            work.visit(1)?;
            include(lower, upper.min((at - pitch).min(at.next_down())));
            lower = lower.max((at + pitch).max(at.next_up()));
        }
        include(lower, upper);
        let mut capacity = 0usize;
        for range in self.ranges.iter_mut().rev() {
            work.visit(1)?;
            range.after = capacity;
            let span = range.limits[1] - range.limits[0];
            let further = if span == 0.0 {
                0
            } else if pitch == 0.0 {
                self.remaining
            } else {
                (span / pitch).floor() as usize
            };
            capacity = capacity
                .saturating_add(further.saturating_add(1))
                .min(self.remaining);
        }
        Ok(capacity >= self.remaining)
    }

    pub(super) fn seat(&mut self, preferred: f64, work: &mut Work<'_>) -> LayoutResult<f64> {
        loop {
            work.visit(1)?;
            let range = self.ranges.get(self.cursor).ok_or(PRECISION)?;
            let [low, high] = range.limits;
            let must_stay = (self.remaining - 1).saturating_sub(range.after);
            let latest = (high - must_stay as f64 * self.pitch).max(low);
            if range.after >= self.remaining
                && self
                    .ranges
                    .get(self.cursor + 1)
                    .is_some_and(|next| preferred > latest.midpoint(next.limits[0]))
            {
                self.cursor += 1;
                continue;
            }
            let seat = preferred.clamp(low, latest);
            self.remaining -= 1;
            let next = (seat + self.pitch).max(seat.next_up());
            if next > high {
                self.cursor += 1;
            } else {
                self.ranges[self.cursor].limits[0] = next;
            }
            return Ok(seat);
        }
    }
}
