use super::{
    PaintCharge, RoutePaintError, RoutePaintScratch, RoutePoint, may_use_rounded_crossbar,
};
use crate::resources::OperationWorkMeter;
use crate::route_types::{Marker, Side};
use crate::{Error, Result};
#[cfg(feature = "layout-shoal")]
use merman_layout_shoal::{LayoutError, WorkControl, WorkError};
use merman_model::OperationPhase;

/// Work for one canonical painter, debited at the operation phase that uses it.
#[derive(Clone, Copy)]
pub struct RoutePaintWork<'a> {
    meter: &'a OperationWorkMeter,
    phase: OperationPhase,
}

impl<'a> RoutePaintWork<'a> {
    pub fn new(meter: &'a OperationWorkMeter, phase: OperationPhase) -> Self {
        Self { meter, phase }
    }

    pub fn charge(self, units: usize) -> Result<()> {
        Ok(self.meter.charge_work(units, self.phase)?)
    }

    pub fn reserve<T>(self, values: &mut Vec<T>, additional: usize) -> Result<()> {
        self.with_charge(|work| work.reserve(values, additional))
            .map_err(|error| self.map_error(error, None))
    }

    pub fn try_reserve<T>(self, values: &mut Vec<T>, additional: usize) -> Result<()> {
        PaintCharge::try_reserve(values, additional).map_err(|error| self.map_error(error, None))
    }

    pub(super) fn with_charge<T>(self, use_charge: impl FnOnce(PaintCharge<'_>) -> T) -> T {
        let charge = |units| {
            #[cfg(feature = "layout-shoal")]
            {
                let mut control = self;
                control
                    .charge_with_checkpoint(units)
                    .map_err(RoutePaintError::Work)
            }
            #[cfg(not(feature = "layout-shoal"))]
            self.meter
                .charge_work(units, self.phase)
                .map_err(|_| RoutePaintError::WorkRejected)
        };
        use_charge(PaintCharge(Some(&charge)))
    }

    pub fn may_use_rounded_crossbar(
        self,
        points: &[RoutePoint],
        sides: (Side, Side),
        markers: (Marker, Marker),
        scratch: &mut RoutePaintScratch,
    ) -> Result<bool> {
        self.with_charge(|work| may_use_rounded_crossbar(points, sides, markers, scratch, work))
            .map_err(|error| self.map_error(error, None))
    }

    pub fn map_error(self, error: RoutePaintError, edge_id: Option<&str>) -> Error {
        if let Err(terminal) = self.meter.checkpoint(self.phase) {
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

    #[cfg(feature = "layout-shoal")]
    pub(crate) fn map_clearance_error(self, error: LayoutError) -> Error {
        match error {
            LayoutError::AllocationLimit => {
                self.map_error(RoutePaintError::ClearanceAllocationFailed, None)
            }
            LayoutError::Work(WorkError::ArithmeticOverflow) => {
                self.meter.arithmetic_overflow().into()
            }
            LayoutError::Work(error) => self.map_error(RoutePaintError::Work(error), None),
            error => Error::InvalidModel {
                message: format!("Could not build route clearance: {error}"),
            },
        }
    }
}

#[cfg(feature = "layout-shoal")]
impl WorkControl for RoutePaintWork<'_> {
    fn check(&mut self) -> std::result::Result<(), WorkError> {
        self.meter
            .checkpoint(self.phase)
            .map_err(|_| WorkError::Interrupted)
    }

    fn charge(&mut self, units: usize) -> std::result::Result<(), WorkError> {
        self.charge_with_checkpoint(units)
    }

    fn charge_with_checkpoint(&mut self, units: usize) -> std::result::Result<(), WorkError> {
        self.meter
            .charge_work(units, self.phase)
            .map_err(|_| WorkError::Interrupted)
    }
}
