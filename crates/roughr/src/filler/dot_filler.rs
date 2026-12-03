use std::borrow::BorrowMut;
use std::marker::PhantomData;

use euclid::default::Point2D;
use euclid::Trig;
use num_traits::{Float, FromPrimitive};

use super::scan_line_hachure::polygon_hachure_lines_with_control;
use super::traits::PatternFiller;
use crate::core::{_c, _cc, OpSet, OpSetType, Options};
use crate::renderer::ellipse_with_control;
use crate::work::{finite, UnlimitedWork, WorkControl, WorkError};

pub struct DotFiller<F> {
    _phantom: PhantomData<F>,
}

impl<F, P> PatternFiller<F, P> for DotFiller<F>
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
impl<F: Float + Trig + FromPrimitive> DotFiller<F> {
    pub fn new() -> Self {
        DotFiller {
            _phantom: PhantomData,
        }
    }

    pub(crate) fn fill_polygons_with_control(
        &self,
        polygons: &mut [Vec<Point2D<F>>],
        o: &mut Options,
        control: &mut impl WorkControl,
    ) -> Result<OpSet<F>, WorkError> {
        let mut gap = _c::<F>(o.hachure_gap.unwrap_or(-1.0));
        finite(&[gap])?;
        if gap < F::zero() {
            gap = _c::<F>(o.stroke_width.unwrap_or(1.0)) * _c::<F>(4.0);
        }
        finite(&[gap])?;
        gap = gap.max(_c::<F>(0.1));
        let mut diameter = _c::<F>(o.fill_weight.unwrap_or(-1.0));
        finite(&[diameter])?;
        if diameter < F::zero() {
            diameter = _c::<F>(o.stroke_width.unwrap_or(1.0)) / _c::<F>(2.0);
        }
        if !diameter.is_finite() || diameter < F::zero() {
            return Err(WorkError::InvalidGeometry);
        }

        o.set_hachure_angle(Some(0.0));
        let lines = polygon_hachure_lines_with_control(polygons, o, control)?;
        let mut ops = Vec::new();
        let ro = gap / _c::<F>(4.0);
        for line in lines {
            control.charge(1)?;
            let length = line.length();
            let dl = length / gap;
            let count = dl.ceil() - F::one();
            if count < F::zero() {
                continue;
            }
            let offset = length - (count * gap);
            let x = ((line.start_point.x + line.end_point.x) / _c::<F>(2.0)) - (gap / _c::<F>(4.0));
            let min_y = F::min(line.start_point.y, line.end_point.y);
            let repeats = count.to_u64().ok_or(WorkError::InvalidGeometry)?;
            for index in 0..repeats {
                control.charge(1)?;
                let y = min_y + offset + (F::from(index).ok_or(WorkError::InvalidGeometry)? * gap);
                let cx = (x - ro) + _cc::<F>(o.random()) * _c::<F>(2.0) * ro;
                let cy = (y - ro) + _cc::<F>(o.random()) * _c::<F>(2.0) * ro;
                let ellipse_ops = ellipse_with_control(cx, cy, diameter, diameter, o, control)?;
                ops.extend(ellipse_ops.ops);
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

impl<F: Float + Trig + FromPrimitive> Default for DotFiller<F> {
    fn default() -> Self {
        Self::new()
    }
}
