use std::borrow::BorrowMut;
use std::marker::PhantomData;

use euclid::default::Point2D;
use euclid::Trig;
use num_traits::{Float, FromPrimitive};

use super::scan_line_hachure::ScanlineHachureFiller;
use super::traits::PatternFiller;
use crate::core::{OpSet, OpSetType, Options};
use crate::work::{UnlimitedWork, WorkControl, WorkError};

pub struct HatchFiller<F> {
    _phantom: PhantomData<F>,
    hachure_filler: ScanlineHachureFiller<F>,
}

impl<F, P> PatternFiller<F, P> for HatchFiller<F>
where
    F: Float + Trig + FromPrimitive,
    P: BorrowMut<Vec<Vec<Point2D<F>>>>,
{
    fn fill_polygons(&self, mut polygon_list: P, o: &mut Options) -> crate::core::OpSet<F> {
        self.fill_polygons_with_control(polygon_list.borrow_mut(), o, &mut UnlimitedWork)
            .unwrap_or_else(|_| OpSet {
                op_set_type: OpSetType::FillSketch,
                ops: Vec::new(),
                size: None,
                path: None,
            })
    }
}

impl<F: Float + Trig + FromPrimitive> HatchFiller<F> {
    pub(crate) fn fill_polygons_with_control(
        &self,
        polygons: &mut [Vec<Point2D<F>>],
        options: &mut Options,
        control: &mut impl WorkControl,
    ) -> Result<OpSet<F>, WorkError> {
        let mut first = self
            .hachure_filler
            .fill_polygons_with_control(polygons, options, control)?;
        let second_angle = options.hachure_angle.unwrap_or(0.0) + 90.0;
        let mut second = self.hachure_filler.fill_polygons_at_angle(
            polygons,
            options,
            Some(second_angle),
            control,
        )?;
        control.charge(second.ops.len())?;
        first.ops.append(&mut second.ops);
        Ok(first)
    }

    pub fn new() -> Self {
        HatchFiller {
            _phantom: PhantomData,
            hachure_filler: ScanlineHachureFiller::new(),
        }
    }
}

impl<F: Float + Trig + FromPrimitive> Default for HatchFiller<F> {
    fn default() -> Self {
        Self::new()
    }
}
