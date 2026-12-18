#[derive(Clone, Copy, Debug)]
pub struct Scale {
    min: f64,
    max: f64,
}
impl Scale {
    pub fn new(first: f64, last: f64) -> Self {
        let finite = |value: f64| if value.is_finite() { value } else { 0.0 };
        let first = finite(first);
        let last = finite(last);
        Self {
            min: first.min(last),
            max: first.max(last),
        }
    }
    pub fn domain(self) -> (f64, f64) {
        (self.min, self.max)
    }
    pub fn fraction(self, value: f64) -> f64 {
        if value.is_nan() || value <= self.min {
            return 0.0;
        }
        if value >= self.max {
            return 1.0;
        }
        let span = self.max - self.min;
        if span.is_finite() {
            (value - self.min) / span
        } else {
            (value / 2.0 - self.min / 2.0) / (self.max / 2.0 - self.min / 2.0)
        }
    }
    pub fn cell(self, value: f64, cells: usize) -> usize {
        let end = cells.saturating_sub(1);
        ((self.fraction(value) * end as f64).round() as usize).min(end)
    }
    pub fn zero(self, cells: usize) -> usize {
        self.cell(0.0, cells)
    }
    pub fn ticks(self, count: usize) -> Vec<f64> {
        let count = count.min(256);
        if count == 0 {
            return Vec::new();
        }
        if self.min == self.max || count == 1 {
            return vec![self.min];
        }
        let span = self.max - self.min;
        let raw = span / (count - 1) as f64;
        if !raw.is_finite() || raw == 0.0 {
            return vec![self.min, self.max];
        }
        let power = 10f64.powi(raw.log10().floor() as i32);
        let step = [1., 2., 5., 10.]
            .into_iter()
            .map(|factor| factor * power)
            .find(|step| *step >= raw && step.is_finite() && *step > 0.0);
        let Some(step) = step else {
            return vec![self.min, self.max];
        };
        let first = (self.min / step).ceil();
        let mut ticks = Vec::new();
        for index in 0..count {
            let tick = (first + index as f64) * step;
            if tick > self.max {
                break;
            }
            if tick >= self.min && ticks.last() != Some(&tick) {
                ticks.push(tick)
            }
        }
        if ticks.len() < 2 {
            vec![self.min, self.max]
        } else {
            ticks
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TimeScale {
    start: i64,
    end: i64,
}
impl TimeScale {
    pub fn new(first: i64, last: i64) -> Self {
        Self {
            start: first.min(last),
            end: first.max(last),
        }
    }
    pub fn cell(self, timestamp: i64, cells: usize) -> usize {
        let span = self.end.abs_diff(self.start) as u128;
        if span == 0 {
            return 0;
        }
        let elapsed = timestamp.clamp(self.start, self.end).abs_diff(self.start) as u128;
        ((elapsed * cells.saturating_sub(1) as u128 + span / 2) / span) as usize
    }
    pub fn ticks(self, count: usize) -> Vec<i64> {
        let span = self.end.abs_diff(self.start);
        let mut ticks: Vec<_> = Scale::new(0., span as f64)
            .ticks(count)
            .into_iter()
            .map(|offset| {
                self.start
                    .saturating_add_unsigned((offset as u64).min(span))
            })
            .collect();
        ticks.dedup();
        ticks
    }
}
