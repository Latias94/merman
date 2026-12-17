use std::{cmp::Ordering, error::Error, fmt};

/// Error returned by a [`WorkControl`] implementation when layout work cannot continue.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkError {
    /// The caller cancelled the operation or exhausted its work/deadline budget.
    Interrupted,
    /// A work-unit counter or graph size exceeded representable bounds.
    ArithmeticOverflow,
}

impl fmt::Display for WorkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Interrupted => "layout work interrupted",
            Self::ArithmeticOverflow => "layout arithmetic overflow",
        })
    }
}

impl Error for WorkError {}

/// One control per operation. `check` polls cancellation without consuming units.
pub trait WorkControl {
    /// Polls cancellation and deadline state without charging any work units.
    ///
    /// # Errors
    ///
    /// Returns [`WorkError::Interrupted`] if the operation has been cancelled or timed out.
    fn check(&mut self) -> Result<(), WorkError>;

    /// Polls cancellation and admits the requested work.
    ///
    /// # Errors
    ///
    /// Returns [`WorkError`] if the operation is cancelled, exceeds its work budget, or overflows.
    fn charge(&mut self, units: u64) -> Result<(), WorkError>;

    /// Attempts to charge optional work while leaving `headroom` units for required work.
    /// Declining with `Ok(false)` leaves the operation active and consumes no units.
    /// An override must poll cancellation even when it declines work or `units` is zero.
    fn try_charge_optional(&mut self, units: u64, _headroom: u64) -> Result<bool, WorkError> {
        self.check()?;
        if units != 0 {
            self.charge(units)?;
        }
        Ok(true)
    }
}

/// Unlimited, non-cancellable [`WorkControl`] for tests and unbounded local runs.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopWorkControl;

impl WorkControl for NoopWorkControl {
    fn check(&mut self) -> Result<(), WorkError> {
        Ok(())
    }
    fn charge(&mut self, _units: u64) -> Result<(), WorkError> {
        Ok(())
    }
}

/// Failure returned by Shoal layout and routing entrypoints.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum LayoutError {
    /// Caller-supplied graph, options, or geometry violated an API invariant.
    InvalidInput(&'static str),
    /// Finite input or intermediate geometry cannot be represented at the required spacing.
    Precision(&'static str),
    /// The current placement or routing constraints admit no usable route.
    Unroutable(&'static str),
    /// The input uses a graph construct not supported by the selected solver mode.
    Unsupported(&'static str),
    /// Internal vector or workspace allocation failed under fallible reservation.
    AllocationLimit,
    /// Cooperative cancellation, work budget exhaustion, or arithmetic overflow from [`WorkControl`].
    Work(WorkError),
}

impl fmt::Display for LayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(reason) | Self::Precision(reason) | Self::Unroutable(reason) => {
                f.write_str(reason)
            }
            Self::Unsupported(construct) => write!(f, "Shoal does not support {construct}"),
            Self::AllocationLimit => f.write_str("Shoal could not allocate layout storage"),
            Self::Work(error) => error.fmt(f),
        }
    }
}

impl Error for LayoutError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Work(error) => Some(error),
            _ => None,
        }
    }
}

impl From<WorkError> for LayoutError {
    fn from(error: WorkError) -> Self {
        Self::Work(error)
    }
}

pub(crate) type LayoutResult<T> = Result<T, LayoutError>;

pub(crate) fn count_u32(count: usize) -> LayoutResult<u32> {
    u32::try_from(count).map_err(|_| WorkError::ArithmeticOverflow.into())
}

pub(crate) fn reserved<T>(len: usize) -> LayoutResult<Vec<T>> {
    let mut vec = Vec::new();
    vec.try_reserve_exact(len)
        .map_err(|_| LayoutError::AllocationLimit)?;
    Ok(vec)
}

pub(crate) fn filled<T: Clone>(len: usize, value: T) -> LayoutResult<Vec<T>> {
    let mut vec = reserved(len)?;
    vec.resize(len, value);
    Ok(vec)
}

pub(crate) fn push<T>(vec: &mut Vec<T>, value: T) -> LayoutResult<()> {
    vec.try_reserve(1)
        .map_err(|_| LayoutError::AllocationLimit)?;
    vec.push(value);
    Ok(())
}

pub(crate) struct Work<'a> {
    control: &'a mut dyn WorkControl,
    pending: u64,
    total: u64,
    optional: Option<Allowance>,
    optional_declined: bool,
    pub(crate) editor_choice: bool,
}

struct Allowance {
    limit: u64,
    headroom: u64,
}

impl<'a> Work<'a> {
    pub(crate) fn new(control: &'a mut dyn WorkControl) -> Self {
        Self {
            control,
            pending: 0,
            total: 0,
            optional: None,
            optional_declined: false,
            editor_choice: false,
        }
    }

    pub(crate) fn check(&mut self) -> LayoutResult<()> {
        Ok(self.control.check()?)
    }

    /// Admit one unit for each item in a platform-sized slice or buffer.
    pub(crate) fn charge(&mut self, count: usize) -> LayoutResult<()> {
        self.charge_units(count as u64)
    }

    /// Admit a bulk operation and any preceding partial traversal batch.
    pub(crate) fn charge_units(&mut self, units: u64) -> LayoutResult<()> {
        let units = self
            .pending
            .checked_add(units)
            .ok_or(WorkError::ArithmeticOverflow)?;
        if units != 0 {
            let total = self
                .total
                .checked_add(units)
                .ok_or(WorkError::ArithmeticOverflow)?;
            if let Some(ref allowance) = self.optional {
                let admitted = if total > allowance.limit {
                    self.check()?;
                    false
                } else {
                    self.control
                        .try_charge_optional(units, allowance.headroom)?
                };
                if !admitted {
                    self.optional_declined = true;
                    return Err(WorkError::Interrupted.into());
                }
            } else {
                self.control.charge(units)?;
            }
            self.total = total;
            self.pending = 0;
        }
        Ok(())
    }

    #[inline]
    pub(crate) fn visit(&mut self, units: usize) -> LayoutResult<()> {
        self.pending = self
            .pending
            .checked_add(units as u64)
            .ok_or(WorkError::ArithmeticOverflow)?;
        if self.pending >= 512 {
            self.charge(0)?;
        }
        Ok(())
    }

    pub(crate) fn finish(&mut self) -> LayoutResult<()> {
        self.charge(0)?;
        self.check()
    }

    #[cfg_attr(not(feature = "compound"), allow(dead_code))]
    pub(crate) fn completed(&self) -> u64 {
        self.total
    }

    pub(crate) fn capture_editor_choice<T>(
        &mut self,
        draw: impl FnOnce(&mut Self) -> LayoutResult<T>,
    ) -> LayoutResult<(T, bool)> {
        let previous = std::mem::take(&mut self.editor_choice);
        let result = draw(self);
        let chosen = std::mem::replace(&mut self.editor_choice, previous);
        Ok((result?, chosen))
    }

    /// Bounds a comparison by the work already spent and leaves the same headroom for the caller.
    pub(crate) fn compare<T>(
        &mut self,
        draw: impl FnOnce(&mut Work<'_>) -> LayoutResult<T>,
    ) -> LayoutResult<Option<T>> {
        self.compare_with_limit(None, draw)
    }

    pub(crate) fn compare_with_limit<T>(
        &mut self,
        limit: Option<u64>,
        draw: impl FnOnce(&mut Work<'_>) -> LayoutResult<T>,
    ) -> LayoutResult<Option<T>> {
        self.finish()?;
        if self.optional.is_some() {
            // A nested redraw belongs to the enclosing trial. Keep its charges and
            // cancellation in that trial instead of giving it a fresh allowance.
            let drawing = draw(self)?;
            self.finish()?;
            return Ok(Some(drawing));
        }
        let limit = limit.unwrap_or(self.total);
        let Some(headroom) = limit.checked_mul(2) else {
            return Ok(None);
        };
        if !self.control.try_charge_optional(0, headroom)? {
            return Ok(None);
        }
        let mut comparison = Work::new(self.control);
        comparison.optional = Some(Allowance {
            limit,
            headroom: limit,
        });
        let result = draw(&mut comparison).and_then(|drawing| {
            comparison.finish()?;
            Ok(drawing)
        });
        if comparison.optional_declined {
            self.check()?;
            return Ok(None);
        }
        result.map(Some)
    }

    /// Replenishes local trial room after a caller proves an improvement. The shared
    /// meter still charges the completed attempt and reserves the original headroom.
    #[cfg_attr(not(feature = "compound"), allow(dead_code))]
    pub(crate) fn retain_trial_room_after_progress(&mut self, started: u64) {
        if let Some(allowance) = &mut self.optional {
            allowance.limit = allowance
                .limit
                .saturating_add(self.total.saturating_sub(started));
        }
    }

    /// Score an existing drawing before attempting a redraw. Count the settled score as
    /// part of the baseline cost while retaining the original headroom for the caller.
    #[cfg_attr(not(feature = "compound"), allow(dead_code))]
    pub(crate) fn compare_scored<S, Score, T>(
        &mut self,
        limit: u64,
        state: &mut S,
        score: impl FnOnce(&S, &mut Work<'_>) -> LayoutResult<Score>,
        redraw: impl FnOnce(&mut S, Score, &mut Work<'_>) -> LayoutResult<T>,
    ) -> LayoutResult<Option<T>> {
        let outermost = self.optional.is_none();
        self.compare_with_limit(Some(limit), |trial| {
            let score = score(state, trial)?;
            trial.finish()?;
            if outermost && let Some(allowance) = &mut trial.optional {
                // Give the redraw its own solve and score, using only the selected trial.
                allowance.limit = allowance
                    .limit
                    .saturating_add(trial.total.saturating_mul(2));
            }
            redraw(state, score, trial)
        })
    }

    pub(crate) fn charge_sort(&mut self, len: usize) -> LayoutResult<()> {
        if len > 1 {
            self.charge_units(
                (len as u64)
                    .checked_mul(u64::from(len.ilog2()) + 1)
                    .ok_or(WorkError::ArithmeticOverflow)?,
            )?;
        }
        Ok(())
    }

    /// Admit the full comparison budget before entering the standard library sort.
    pub(crate) fn sort(
        &mut self,
        values: &mut [usize],
        cmp: impl Fn(&usize, &usize) -> Ordering,
    ) -> LayoutResult<()> {
        self.sort_dyn(values, &cmp)
    }

    fn sort_dyn(
        &mut self,
        values: &mut [usize],
        cmp: &dyn Fn(&usize, &usize) -> Ordering,
    ) -> LayoutResult<()> {
        if values.len() > 1 {
            self.charge_sort(values.len())?;
            sort_indices(values, cmp);
            self.check()?;
        }
        Ok(())
    }
}

/// Single compiled `usize` unstable sort shared across all `Work::sort` and index-sort callers
/// so `core::slice::sort::unstable` is not monomorphized per comparator closure.
pub(crate) fn sort_indices(values: &mut [usize], cmp: &dyn Fn(&usize, &usize) -> Ordering) {
    values.sort_unstable_by(|a, b| cmp(a, b));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observer_only_control_admits_and_charges_the_same_trials_as_noop() {
        #[derive(Default)]
        struct Observer(u64);
        impl WorkControl for Observer {
            fn check(&mut self) -> Result<(), WorkError> {
                Ok(())
            }
            fn charge(&mut self, units: u64) -> Result<(), WorkError> {
                self.0 += units;
                Ok(())
            }
        }
        let solve = |control: &mut dyn WorkControl| {
            let mut work = Work::new(control);
            work.charge(100).unwrap();
            work.compare(|trial| {
                trial.visit(47)?;
                Ok(42)
            })
            .unwrap()
        };
        let mut observer = Observer::default();
        assert_eq!(solve(&mut observer), solve(&mut NoopWorkControl));
        assert_eq!(observer.0, 147);
    }

    #[test]
    fn work_and_comparison_headroom_can_exceed_u32() {
        #[derive(Default)]
        struct Meter {
            used: u64,
            headroom: u64,
        }

        impl WorkControl for Meter {
            fn check(&mut self) -> Result<(), WorkError> {
                Ok(())
            }

            fn charge(&mut self, units: u64) -> Result<(), WorkError> {
                self.used = self
                    .used
                    .checked_add(units)
                    .ok_or(WorkError::ArithmeticOverflow)?;
                Ok(())
            }

            fn try_charge_optional(
                &mut self,
                units: u64,
                headroom: u64,
            ) -> Result<bool, WorkError> {
                if units == 0 {
                    self.headroom = headroom;
                }
                self.charge(units)?;
                Ok(true)
            }
        }

        let mut meter = Meter::default();
        let mut work = Work::new(&mut meter);
        let units = u64::from(u32::MAX) + 512;
        work.visit(511).unwrap();
        work.charge_units(units - 511).unwrap();
        assert_eq!(work.completed(), units);
        assert_eq!(
            work.compare(|trial| trial.charge_units(units)),
            Ok(Some(()))
        );
        assert_eq!(work.finish(), Ok(()));
        assert_eq!(meter.used, 2 * units);
        assert_eq!(meter.headroom, 2 * units);
    }

    #[test]
    fn optional_comparison_distinguishes_its_bound_from_interruption() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        work.charge(4).unwrap();

        let declined = work.compare(|trial| {
            trial.charge(3)?;
            trial.charge(2)?;
            Ok(1)
        });
        assert_eq!(declined, Ok(None));
        assert_eq!(work.total, 4);

        let interrupted = work.compare(|_| Err::<(), _>(WorkError::Interrupted.into()));
        assert_eq!(interrupted, Err(LayoutError::Work(WorkError::Interrupted)));
        assert_eq!(work.finish(), Ok(()));
    }

    #[test]
    fn nested_comparisons_spend_the_enclosing_allowance() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        work.charge(5).unwrap();
        let result = work.compare(|trial| {
            trial.charge(3)?;
            trial.compare(|nested| nested.charge(2))?;
            trial.charge(1)
        });
        assert_eq!(result, Ok(None));
        assert_eq!(work.finish(), Ok(()));
    }

    #[test]
    fn a_scored_redraw_uses_only_the_selected_solve_allowance() {
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        work.charge(5).unwrap();
        let draw = |units| {
            move |_: &mut (), measured, trial: &mut Work<'_>| {
                assert_eq!(measured, 2);
                trial.charge(units)
            }
        };
        let score = |_: &(), trial: &mut Work<'_>| {
            trial.charge(2)?;
            Ok(2)
        };
        assert_eq!(
            work.compare_scored(3, &mut (), score, draw(5)),
            Ok(Some(()))
        );
        assert_eq!(work.compare_scored(3, &mut (), score, draw(6)), Ok(None));
        let nested = work.compare(|trial| {
            trial.compare_scored(6, &mut (), score, draw(4))?;
            Ok(())
        });
        assert_eq!(nested, Ok(None));
    }

    #[test]
    fn a_failed_reservation_is_an_allocation_error() {
        assert_eq!(
            reserved::<usize>(usize::MAX),
            Err(LayoutError::AllocationLimit)
        );
    }

    #[test]
    fn sort_admits_its_checked_budget_before_comparing() {
        struct Denied;
        impl WorkControl for Denied {
            fn check(&mut self) -> Result<(), WorkError> {
                Ok(())
            }
            fn charge(&mut self, units: u64) -> Result<(), WorkError> {
                assert_eq!(units, 4 * (2 + 1));
                Err(WorkError::ArithmeticOverflow)
            }
        }
        let mut ids = [1, 3, 2, 0];
        let result = Work::new(&mut Denied).sort(&mut ids, |_, _| panic!("sort was denied"));
        assert_eq!(
            result,
            Err(LayoutError::Work(WorkError::ArithmeticOverflow))
        );
        assert_eq!(ids, [1, 3, 2, 0]);
    }

    #[test]
    fn traversal_batches_exactly_and_polls_cancellation_on_charge() {
        #[derive(Default)]
        struct Control {
            charged: u64,
            interrupted: bool,
        }
        impl WorkControl for Control {
            fn check(&mut self) -> Result<(), WorkError> {
                if self.interrupted {
                    Err(WorkError::Interrupted)
                } else {
                    Ok(())
                }
            }
            fn charge(&mut self, units: u64) -> Result<(), WorkError> {
                self.check()?;
                self.charged += units;
                Ok(())
            }
        }
        let mut control = Control::default();
        let mut work = Work::new(&mut control);
        work.visit(511).unwrap();
        assert_eq!(work.total, 0);
        work.visit(3).unwrap();
        assert_eq!(work.total, 514);
        work.visit(9).unwrap();
        work.finish().unwrap();
        assert_eq!(control.charged, 523);
        control.interrupted = true;
        assert_eq!(
            Work::new(&mut control).visit(512),
            Err(WorkError::Interrupted.into())
        );
        assert_eq!(control.charged, 523);
    }
}
