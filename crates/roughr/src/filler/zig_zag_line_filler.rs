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

pub struct ZigZagLineFiller<F> {
    _phantom: PhantomData<F>,
}

impl<F, P> PatternFiller<F, P> for ZigZagLineFiller<F>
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

impl<F: Float + Trig + FromPrimitive> ZigZagLineFiller<F> {
    pub fn new() -> Self {
        ZigZagLineFiller {
            _phantom: PhantomData,
        }
    }

    pub(crate) fn fill_polygons_with_control(
        &self,
        polygons: &mut [Vec<Point2D<F>>],
        o: &mut Options,
        control: &mut impl WorkControl,
    ) -> Result<OpSet<F>, WorkError> {
        let mut gap = o.hachure_gap.map(_c::<F>).unwrap_or_else(|| _c::<F>(-1.0));
        finite(&[gap])?;
        if gap < F::zero() {
            gap = o.stroke_width.map(_c::<F>).unwrap_or_else(|| _c::<F>(1.0)) * _c::<F>(4.0);
        }
        finite(&[gap])?;
        gap = gap.max(_c::<F>(0.1));

        let mut zig_zag_offset = o
            .zigzag_offset
            .map(_c::<F>)
            .unwrap_or_else(|| _c::<F>(-1.0));
        if zig_zag_offset < F::zero() {
            zig_zag_offset = gap;
        }
        let period = _c::<F>(2.0) * zig_zag_offset;
        if !period.is_finite() || period <= F::zero() {
            return Err(WorkError::InvalidGeometry);
        }
        let scan_gap = (gap + zig_zag_offset)
            .to_f32()
            .filter(|gap| gap.is_finite())
            .ok_or(WorkError::InvalidGeometry)?;
        let lines =
            polygon_hachure_lines_with_overrides(polygons, o, None, Some(scan_gap), control)?;

        let mut ops = vec![];
        for line in lines {
            control.charge(1)?;
            let length = line.length();
            let repeats = (length / period)
                .round()
                .to_isize()
                .ok_or(WorkError::InvalidGeometry)?;
            let mut p1 = line.start_point;
            let mut p2 = line.end_point;
            if p1.x > p2.x {
                p1 = line.end_point;
                p2 = line.start_point;
            }

            let alpha = ((p2.y - p1.y) / (p2.x - p1.x)).atan();

            for index in 0..repeats {
                let lstart = _c::<F>(index as f32) * _c::<F>(2.0) * zig_zag_offset;
                let lend = _c::<F>((index + 1) as f32) * _c::<F>(2.0) * zig_zag_offset;
                let dz = (zig_zag_offset.powi(2) * _c::<F>(2.0)).sqrt();
                let start: Point2D<F> = point2(
                    p1.x + lstart * num_traits::Float::cos(alpha),
                    p1.y + lstart * num_traits::Float::sin(alpha),
                );
                let end: Point2D<F> = point2(
                    p1.x + lend * num_traits::Float::cos(alpha),
                    p1.y + lend * num_traits::Float::sin(alpha),
                );
                let middle: Point2D<F> = point2(
                    start.x + dz * num_traits::Float::cos(alpha + _c::<F>(f32::PI() / 4.0)),
                    start.y + dz * num_traits::Float::sin(alpha + _c::<F>(f32::PI() / 4.0)),
                );
                append_double_line_with_control_into(&mut ops, start, middle, o, true, control)?;
                append_double_line_with_control_into(&mut ops, middle, end, o, true, control)?;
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

impl<F: Float + Trig + FromPrimitive> Default for ZigZagLineFiller<F> {
    fn default() -> Self {
        Self::new()
    }
}
