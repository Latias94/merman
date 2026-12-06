use std::borrow::BorrowMut;
use std::marker::PhantomData;

use euclid::default::Point2D;
use euclid::{point2, Trig};
use num_traits::{Float, FromPrimitive};

use super::scan_line_hachure::polygon_hachure_lines_with_control;
use super::traits::PatternFiller;
use crate::core::{_c, OpSet, OpSetType, Options};
use crate::renderer::append_double_line_with_control_into;
use crate::work::{UnlimitedWork, WorkControl, WorkError};

pub struct DashedFiller<F> {
    _phantom: PhantomData<F>,
}

impl<F, P> PatternFiller<F, P> for DashedFiller<F>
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
impl<F: Float + Trig + FromPrimitive> DashedFiller<F> {
    pub fn new() -> Self {
        DashedFiller {
            _phantom: PhantomData,
        }
    }

    pub(crate) fn fill_polygons_with_control(
        &self,
        polygons: &mut [Vec<Point2D<F>>],
        o: &mut Options,
        control: &mut impl WorkControl,
    ) -> Result<OpSet<F>, WorkError> {
        let dash_offset: F = o.dash_offset.map(_c).unwrap_or_else(|| _c(-1.0));
        let offset = if dash_offset < _c(0.0) {
            let hachure_gap: F = o.hachure_gap.map(_c).unwrap_or_else(|| _c(-1.0));
            if hachure_gap < _c(0.0) {
                o.stroke_width.map(_c::<F>).unwrap_or_else(|| _c(1.0)) * _c(4.0)
            } else {
                hachure_gap
            }
        } else {
            dash_offset
        };
        let dash_gap = o.dash_gap.map(_c).unwrap_or_else(|| _c(-1.0));
        let gap: F = if dash_gap < _c(0.0) {
            let hachure_gap = o.hachure_gap.map(_c).unwrap_or_else(|| _c(-1.0));
            if hachure_gap < _c(0.0) {
                o.stroke_width.map(_c::<F>).unwrap_or_else(|| _c(1.0)) * _c(4.0)
            } else {
                hachure_gap
            }
        } else {
            dash_gap
        };
        let period = offset + gap;
        if !period.is_finite() || period <= F::zero() {
            return Err(WorkError::InvalidGeometry);
        }

        let lines = polygon_hachure_lines_with_control(polygons, o, control)?;
        let mut ops = vec![];

        for line in lines {
            control.charge(1)?;
            let length = line.length();
            let count = (length / period).floor();
            let repeats = count.to_u32().ok_or(WorkError::InvalidGeometry)?;
            let start_offset = (length + gap - (count * period)) / _c(2.0);
            let mut p1 = line.start_point;
            let mut p2 = line.end_point;
            if p1.x > p2.x {
                p1 = line.end_point;
                p2 = line.start_point;
            }
            let alpha = ((p2.y - p1.y) / (p2.x - p1.x)).atan();
            for index in 0..repeats {
                let lstart = F::from(index).ok_or(WorkError::InvalidGeometry)? * period;
                let lend = lstart + offset;
                let start: Point2D<F> = point2(
                    p1.x + (lstart * num_traits::Float::cos(alpha))
                        + (start_offset * num_traits::Float::cos(alpha)),
                    p1.y + lstart * num_traits::Float::sin(alpha)
                        + (start_offset * num_traits::Float::sin(alpha)),
                );
                let end: Point2D<F> = point2(
                    p1.x + (lend * num_traits::Float::cos(alpha))
                        + (start_offset * num_traits::Float::cos(alpha)),
                    p1.y + (lend * num_traits::Float::sin(alpha))
                        + (start_offset * num_traits::Float::sin(alpha)),
                );
                append_double_line_with_control_into(&mut ops, start, end, o, true, control)?;
            }
        }

        Ok(OpSet {
            op_set_type: OpSetType::FillSketch,
            ops,
            size: None,
            path: None,
        })
    }
}

impl<F: Float + Trig + FromPrimitive> Default for DashedFiller<F> {
    fn default() -> Self {
        Self::new()
    }
}
