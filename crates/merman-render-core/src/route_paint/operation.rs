use super::RoutePaintError;
#[cfg(feature = "resources")]
use super::{RoutePaintScratch, step::may_use_rounded_crossbar};
#[cfg(feature = "resources")]
use crate::{
    Error, Result,
    resources::OperationWorkMeter,
    route_types::{Marker, RoutePoint, Side},
};
#[cfg(all(feature = "resources", feature = "layout-shoal"))]
use merman_layout_shoal::{LayoutError, WorkControl, WorkError};
#[cfg(feature = "resources")]
use merman_model::OperationPhase;

/// Work for one canonical painter, debited at the operation phase that uses it.
#[derive(Clone, Copy)]
pub struct RoutePaintWork<'a> {
    #[cfg(feature = "resources")]
    operation: Option<(&'a OperationWorkMeter, OperationPhase)>,
    #[cfg(not(feature = "resources"))]
    lifetime: std::marker::PhantomData<&'a ()>,
}

impl<'a> RoutePaintWork<'a> {
    #[cfg(feature = "resources")]
    pub fn new(meter: &'a OperationWorkMeter, phase: OperationPhase) -> Self {
        Self {
            operation: Some((meter, phase)),
        }
    }

    /// Paint without an operation meter. Detour searches retain a local work limit.
    pub const fn unmetered() -> Self {
        Self {
            #[cfg(feature = "resources")]
            operation: None,
            #[cfg(not(feature = "resources"))]
            lifetime: std::marker::PhantomData,
        }
    }

    fn has_meter(self) -> bool {
        #[cfg(feature = "resources")]
        return self.operation.is_some();
        #[cfg(not(feature = "resources"))]
        false
    }

    #[cfg(feature = "resources")]
    pub fn charge(self, units: usize) -> Result<()> {
        if let Some((meter, phase)) = self.operation {
            meter.charge_work(units, phase)?;
        }
        Ok(())
    }

    pub(super) fn debit(self, units: usize) -> std::result::Result<(), RoutePaintError> {
        #[cfg(feature = "resources")]
        self.charge(units).map_err(|_| {
            #[cfg(feature = "layout-shoal")]
            return RoutePaintError::Work(WorkError::Interrupted);
            #[cfg(not(feature = "layout-shoal"))]
            RoutePaintError::WorkRejected
        })?;
        #[cfg(not(feature = "resources"))]
        let _ = units;
        Ok(())
    }

    pub(super) fn try_reserve_route<T>(
        buffer: &mut Vec<T>,
        additional: usize,
    ) -> std::result::Result<(), RoutePaintError> {
        buffer
            .try_reserve(additional)
            .map_err(|_| RoutePaintError::ShaftAllocationFailed)
    }

    pub(super) fn reserve_route<T>(
        self,
        buffer: &mut Vec<T>,
        additional: usize,
    ) -> std::result::Result<(), RoutePaintError> {
        if buffer.capacity() - buffer.len() < additional {
            self.debit(additional)?;
            Self::try_reserve_route(buffer, additional)?;
        }
        Ok(())
    }

    pub(super) fn reserve_string(
        self,
        buffer: &mut String,
        additional: usize,
    ) -> std::result::Result<(), RoutePaintError> {
        if buffer.capacity() - buffer.len() < additional {
            self.debit(additional.div_ceil(32))?;
            buffer
                .try_reserve(additional)
                .map_err(|_| RoutePaintError::ShaftAllocationFailed)?;
        }
        Ok(())
    }

    #[cfg(feature = "resources")]
    pub fn reserve<T>(self, values: &mut Vec<T>, additional: usize) -> Result<()> {
        self.reserve_route(values, additional)
            .map_err(|error| self.map_error(error, None))
    }

    #[cfg(feature = "resources")]
    pub fn try_reserve<T>(self, values: &mut Vec<T>, additional: usize) -> Result<()> {
        Self::try_reserve_route(values, additional).map_err(|error| self.map_error(error, None))
    }

    #[cfg(feature = "resources")]
    pub fn may_use_rounded_crossbar(
        self,
        points: &[RoutePoint],
        sides: (Side, Side),
        markers: (Marker, Marker),
        scratch: &mut RoutePaintScratch,
    ) -> Result<bool> {
        may_use_rounded_crossbar(points, sides, markers, scratch, self)
            .map_err(|error| self.map_error(error, None))
    }

    /// After crossbar preflight, admit only a stable single offset with unchanged approaches.
    #[doc(hidden)]
    #[cfg(all(feature = "resources", feature = "layout-shoal"))]
    pub fn centered_crossbar_is_certified(
        self,
        points: &[RoutePoint],
        sides: (Side, Side),
        scratch: &RoutePaintScratch,
        roundoff: f64,
    ) -> Result<bool> {
        super::step::centered_crossbar_is_certified(points, sides, scratch, roundoff, self)
            .map_err(|error| self.map_error(error, None))
    }

    #[cfg(feature = "resources")]
    pub fn map_error(self, error: RoutePaintError, edge_id: Option<&str>) -> Error {
        if let Some((meter, phase)) = self.operation
            && let Err(terminal) = meter.checkpoint(phase)
        {
            return terminal.into();
        }
        match error {
            RoutePaintError::ClearanceAllocationFailed | RoutePaintError::ShaftAllocationFailed => {
                Error::LayoutAllocationFailed { backend: "shoal" }
            }
            error => Error::InvalidModel {
                message: edge_id.map_or_else(
                    || format!("Could not paint canonical route: {error}"),
                    |id| format!("Could not paint canonical edge `{id}`: {error}"),
                ),
            },
        }
    }

    #[cfg(all(feature = "resources", feature = "layout-shoal"))]
    pub(crate) fn map_clearance_error(self, error: LayoutError) -> Error {
        match error {
            LayoutError::AllocationLimit => {
                self.map_error(RoutePaintError::ClearanceAllocationFailed, None)
            }
            LayoutError::Work(WorkError::ArithmeticOverflow)
                if let Some((meter, _)) = self.operation =>
            {
                meter.arithmetic_overflow().into()
            }
            LayoutError::Work(error) => self.map_error(RoutePaintError::Work(error), None),
            error => Error::InvalidModel {
                message: format!("Could not build route clearance: {error}"),
            },
        }
    }
}

#[cfg(all(feature = "resources", feature = "layout-shoal"))]
impl WorkControl for RoutePaintWork<'_> {
    fn check(&mut self) -> std::result::Result<(), WorkError> {
        WorkControl::charge(self, 0)
    }

    fn charge(&mut self, units: u64) -> std::result::Result<(), WorkError> {
        if let Some((meter, phase)) = self.operation {
            meter
                .charge_work_units(units, phase)
                .map_err(|_| WorkError::Interrupted)?;
        }
        Ok(())
    }
}

pub(super) const UNMETERED_DETOUR_LIMIT: usize = 4096;
const SHORTCUT_LIMIT: usize = UNMETERED_DETOUR_LIMIT / 8;

/// Metered searches share the operation's ceiling. Limit standalone searches locally.
pub(super) struct DetourBudget<'a> {
    remaining: Option<usize>,
    shortcuts: usize,
    pub(super) work: RoutePaintWork<'a>,
    pub(super) certified_crossbar: bool,
}

impl<'a> DetourBudget<'a> {
    pub(super) fn new(work: RoutePaintWork<'a>, allow_shortcuts: bool) -> Self {
        Self {
            remaining: (!work.has_meter()).then_some(UNMETERED_DETOUR_LIMIT),
            shortcuts: if allow_shortcuts { SHORTCUT_LIMIT } else { 0 },
            work,
            certified_crossbar: false,
        }
    }

    pub(super) fn can_try_shortcut(&self) -> bool {
        // Optional shortcuts leave most of a standalone budget for recovering blocked legs.
        self.shortcuts > 0
            && self
                .remaining
                .is_none_or(|remaining| remaining > UNMETERED_DETOUR_LIMIT - SHORTCUT_LIMIT)
    }

    pub(super) fn visit_shortcut(&mut self) -> std::result::Result<(), RoutePaintError> {
        if !self.can_try_shortcut() {
            return Err(RoutePaintError::DetourBudgetExceeded);
        }
        self.shortcuts -= 1;
        self.visit()
    }

    pub(super) fn visit(&mut self) -> std::result::Result<(), RoutePaintError> {
        if let Some(remaining) = &mut self.remaining {
            *remaining = remaining
                .checked_sub(1)
                .ok_or(RoutePaintError::DetourBudgetExceeded)?;
        }
        self.work.debit(1)
    }
}
