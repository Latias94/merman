use std::borrow::BorrowMut;
use std::marker::PhantomData;

use euclid::default::Point2D;
use euclid::{point2, Trig};
use num_traits::{Float, FloatConst, FromPrimitive};

use super::scan_line_hachure::polygon_hachure_lines_with_overrides;
use super::traits::PatternFiller;
use crate::core::{_c, OpSet, OpSetType, Options};
use crate::renderer::append_double_line_with_control_into;
use crate::work::{finite, UnlimitedWork, WorkControl, WorkError};

pub struct ZigZagFiller<F> {
    _phantom: PhantomData<F>,
}

impl<F, P> PatternFiller<F, P> for ZigZagFiller<F>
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

impl<F: Float + Trig + FromPrimitive> ZigZagFiller<F> {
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
        let scan_gap = gap
            .to_f32()
            .filter(|gap| gap.is_finite())
            .ok_or(WorkError::InvalidGeometry)?;
        let lines =
            polygon_hachure_lines_with_overrides(polygons, o, None, Some(scan_gap), control)?;
        let zig_zag_angle =
            (_c::<F>(f32::PI()) / _c::<F>(180.0)) * _c::<F>(o.hachure_angle.unwrap_or(0.0));
        let dgx = gap * _c::<F>(0.5) * Trig::cos(zig_zag_angle);
        let dgy = gap * _c::<F>(0.5) * Trig::sin(zig_zag_angle);

        let mut ops = Vec::new();
        for line in lines {
            control.charge(1)?;
            let length = line.length();
            finite(&[length])?;
            if length > F::zero() {
                let start = line.start_point;
                for vertex in [
                    point2(start.x - dgx, start.y + dgy),
                    point2(start.x + dgx, start.y - dgy),
                ] {
                    append_double_line_with_control_into(
                        &mut ops,
                        vertex,
                        line.end_point,
                        o,
                        true,
                        control,
                    )?;
                }
            }
        }

        Ok(OpSet {
            ops,
            op_set_type: OpSetType::FillSketch,
            size: None,
            path: None,
        })
    }

    pub fn new() -> Self {
        ZigZagFiller {
            _phantom: PhantomData,
        }
    }
}

impl<F: Float + Trig + FromPrimitive> Default for ZigZagFiller<F> {
    fn default() -> Self {
        Self::new()
    }
}
