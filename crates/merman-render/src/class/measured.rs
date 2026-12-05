//! Class measurement projection for Shoal.

#[cfg(feature = "layout-shoal-flat")]
mod shoal;
#[cfg(feature = "layout-shoal-flat")]
pub(super) use shoal::{ShoalMeasurement, measure_for_shoal};
