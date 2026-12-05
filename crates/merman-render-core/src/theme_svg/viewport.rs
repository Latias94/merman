//! Incremental world-space bounds for native vector paint.

use crate::resources::OperationWorkMeter;
use crate::{Bounds, Error, Result};

#[cfg(feature = "lean-text-layout")]
mod title;
#[cfg(feature = "lean-text-layout")]
pub use title::MeasuredTitle;

/// Accumulates painted bounds in the same operation that emits their geometry.
pub struct ViewportSolver<'a> {
    bounds: Option<Bounds>,
    work: &'a OperationWorkMeter,
}

/// Measured ink relative to the center-aligned title's baseline.
#[derive(Clone, Copy)]
pub struct TitleExtents {
    pub left: f64,
    pub right: f64,
    pub ascent: f64,
    pub descent: f64,
}

impl<'a> ViewportSolver<'a> {
    pub fn new(work: &'a OperationWorkMeter) -> Self {
        Self { bounds: None, work }
    }

    pub fn bounds(&self) -> Option<&Bounds> {
        self.bounds.as_ref()
    }

    pub fn into_bounds(self) -> Option<Bounds> {
        self.bounds
    }

    #[inline(never)]
    pub fn include(&mut self, mut bounds: Bounds, stroke_outset: f64) -> Result<()> {
        self.work.charge_emit_work(1)?;
        if !stroke_outset.is_finite() || stroke_outset < 0.0 || !valid_bounds(&bounds) {
            return Err(invalid_bounds());
        }
        bounds.min_x -= stroke_outset;
        bounds.min_y -= stroke_outset;
        bounds.max_x += stroke_outset;
        bounds.max_y += stroke_outset;
        if !valid_bounds(&bounds) {
            return Err(invalid_bounds());
        }
        Bounds::accumulate_points(&mut self.bounds, bounds.corner_points());
        Ok(())
    }

    pub fn include_marker(
        &mut self,
        marker: super::marker::CanonicalMarkerSpec,
        reference: [f64; 2],
        direction: [f64; 2],
    ) -> Result<()> {
        let bounds = marker
            .bounds(reference, direction)
            .ok_or_else(invalid_bounds)?;
        self.include(bounds, 0.0)
    }

    #[cfg(feature = "theme-elevation-geometry")]
    pub fn include_elevation(
        &mut self,
        silhouette: kurbo::Rect,
        elevation: &merman_theme_contract::v2::Elevation,
    ) -> Result<()> {
        let depth = super::elevation::bounds(elevation, silhouette);
        self.include(
            Bounds {
                min_x: depth.x0,
                min_y: depth.y0,
                max_x: depth.x1,
                max_y: depth.y1,
            },
            0.0,
        )
    }

    #[inline(never)]
    pub fn place_title(&mut self, ink: TitleExtents, gap: f64) -> Result<[f64; 2]> {
        if !gap.is_finite()
            || gap < 0.0
            || ![ink.left, ink.right, ink.ascent, ink.descent]
                .into_iter()
                .all(|value| value.is_finite() && value >= 0.0)
        {
            return Err(invalid_bounds());
        }
        let (x, top, effective_gap) = self.bounds().map_or((0.0, 0.0, 0.0), |bounds| {
            (bounds.min_x.midpoint(bounds.max_x), bounds.min_y, gap)
        });
        let y = top - effective_gap - ink.descent;
        self.include(
            Bounds {
                min_x: x - ink.left,
                min_y: y - ink.ascent,
                max_x: x + ink.right,
                max_y: y + ink.descent,
            },
            0.0,
        )?;
        Ok([x, y])
    }
}

fn valid_bounds(bounds: &Bounds) -> bool {
    [bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y]
        .into_iter()
        .all(f64::is_finite)
        && bounds.min_x <= bounds.max_x
        && bounds.min_y <= bounds.max_y
}

fn invalid_bounds() -> Error {
    Error::InvalidModel {
        message: "native paint has invalid viewport bounds".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measured_title_clears_the_painted_top_and_widens_the_viewport() {
        let work = OperationWorkMeter::new(Default::default());
        let mut viewport = ViewportSolver::new(&work);
        viewport
            .include(
                Bounds {
                    min_x: 15.0,
                    min_y: 20.0,
                    max_x: 35.0,
                    max_y: 44.0,
                },
                2.0,
            )
            .unwrap();
        let anchor = viewport
            .place_title(
                TitleExtents {
                    left: 31.0,
                    right: 36.0,
                    ascent: 8.0,
                    descent: 2.0,
                },
                4.0,
            )
            .unwrap();
        assert_eq!(anchor, [25.0, 12.0]);
        assert_eq!(
            viewport.into_bounds(),
            Some(Bounds {
                min_x: -6.0,
                min_y: 4.0,
                max_x: 61.0,
                max_y: 46.0
            })
        );
    }

    #[test]
    fn place_title_rejects_non_finite_gap_and_negative_extents_and_centers_empty_scenes() {
        let work = OperationWorkMeter::new(Default::default());
        let mut viewport = ViewportSolver::new(&work);
        let valid = TitleExtents {
            left: 10.0,
            right: 10.0,
            ascent: 8.0,
            descent: 2.0,
        };
        assert!(viewport.place_title(valid, f64::NAN).is_err());
        assert!(viewport.place_title(valid, -1.0).is_err());
        assert!(
            viewport
                .place_title(
                    TitleExtents {
                        descent: -1.0,
                        ..valid
                    },
                    0.0
                )
                .is_err()
        );
        // Empty scenes must not be offset by `-gap`.
        assert_eq!(viewport.place_title(valid, 12.0).unwrap(), [0.0, -2.0]);
    }
}
