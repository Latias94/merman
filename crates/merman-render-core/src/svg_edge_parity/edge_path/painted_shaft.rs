use kurbo::{BezPath, ParamCurveArclen, PathSeg, Rect, Shape};

use crate::{
    Result, resources::OperationWorkMeter, route_types::SVG_LENGTH_ACCURACY,
    svg_output::cutout::segments_intersect_rect,
};

use super::{ShaftContacts, shaft_contacts};

/// The painted curve, borrowed from a route painter or decoded once from a legacy path.
#[doc(hidden)]
pub struct PaintedShaft<'a> {
    recorded: &'a [PathSeg],
    parsed: Option<BezPath>,
    units: usize,
}

impl<'a> PaintedShaft<'a> {
    #[inline(never)]
    pub fn prepare(
        d: &str,
        recorded: &'a [PathSeg],
        work: &OperationWorkMeter,
    ) -> Result<Option<Self>> {
        let mut units = recorded.len();
        let parsed = if units == 0 {
            work.charge_emit_work(d.len().div_ceil(16))?;
            let Ok(path) = BezPath::from_svg(d) else {
                return Ok(None);
            };
            units = path.elements().len();
            work.charge_emit_work(units)?;
            Some(path)
        } else {
            None
        };
        Ok(Some(Self {
            recorded,
            parsed,
            units,
        }))
    }

    pub fn segments(&self) -> impl Iterator<Item = PathSeg> + '_ {
        self.recorded
            .iter()
            .copied()
            .chain(self.parsed.iter().flat_map(BezPath::segments))
    }

    #[inline(never)]
    pub fn bounds(&self, work: &OperationWorkMeter) -> Result<Option<Rect>> {
        work.charge_emit_work(self.units)?;
        if !self.recorded.is_empty() {
            Ok(self
                .recorded
                .iter()
                .map(|segment| segment.bounding_box())
                .reduce(|a, b| a.union(b)))
        } else if let Some(parsed) = &self.parsed {
            Ok(parsed
                .segments()
                .map(|segment| segment.bounding_box())
                .reduce(|a, b| a.union(b)))
        } else {
            Ok(None)
        }
    }

    #[inline(never)]
    pub fn contacts(&self, work: &OperationWorkMeter) -> Result<ShaftContacts> {
        if self.recorded.len() > 2 {
            work.charge_emit_work(2)?;
            let start = super::outward_marker_contact(self.recorded[0], true);
            let end = super::outward_marker_contact(self.recorded[self.recorded.len() - 1], false);
            if start.is_some() && end.is_some() {
                return Ok([start, end]);
            }
        }
        work.charge_emit_work(self.units)?;
        if !self.recorded.is_empty() {
            Ok(shaft_contacts(self.recorded.iter().copied()))
        } else if let Some(parsed) = &self.parsed {
            Ok(shaft_contacts(parsed.segments()))
        } else {
            Ok([None; 2])
        }
    }

    #[inline(never)]
    pub fn touches(&self, rect: Rect, outset: f64, work: &OperationWorkMeter) -> Result<bool> {
        work.charge_emit_work(self.units)?;
        if !self.recorded.is_empty() {
            Ok(segments_intersect_rect(
                self.recorded.iter().copied(),
                rect,
                outset,
            ))
        } else if let Some(parsed) = &self.parsed {
            Ok(segments_intersect_rect(parsed.segments(), rect, outset))
        } else {
            Ok(false)
        }
    }

    #[inline(never)]
    pub fn retain_intersections(
        &self,
        rects: &mut Vec<Rect>,
        outset: f64,
        work: &OperationWorkMeter,
    ) -> Result<()> {
        work.charge_emit_work(rects.len().saturating_mul(self.units))?;
        if !self.recorded.is_empty() {
            rects.retain(|rect| {
                segments_intersect_rect(self.recorded.iter().copied(), *rect, outset)
            });
        } else if let Some(parsed) = &self.parsed {
            rects.retain(|rect| segments_intersect_rect(parsed.segments(), *rect, outset));
        } else {
            rects.clear();
        }
        Ok(())
    }

    #[inline(never)]
    pub fn svg_length(&self, work: &OperationWorkMeter) -> Result<Option<f64>> {
        work.charge_emit_work(self.units)?;
        let length = if !self.recorded.is_empty() {
            self.recorded
                .iter()
                .map(|segment| segment.arclen(SVG_LENGTH_ACCURACY))
                .sum()
        } else if let Some(parsed) = &self.parsed {
            parsed
                .segments()
                .map(|segment| segment.arclen(SVG_LENGTH_ACCURACY))
                .sum()
        } else {
            0.0
        };
        Ok(crate::svg_edge_parity::path_length::svg_geometry_length(
            length,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{Point, Vec2};

    #[test]
    fn recorded_and_parsed_shafts_share_curve_bounds_and_terminal_contacts() {
        let work = OperationWorkMeter::new(Default::default());
        let data = "M0 0L0 0C0 0 20 20 40 0L40 0";
        let path = BezPath::from_svg(data).unwrap();
        let segments: Vec<_> = path.segments().collect();
        for recorded in [&[][..], segments.as_slice()] {
            let shaft = PaintedShaft::prepare(data, recorded, &work)
                .unwrap()
                .unwrap();
            assert_eq!(shaft.bounds(&work).unwrap(), Some(path.bounding_box()));
            assert_eq!(
                shaft.contacts(&work).unwrap(),
                [
                    Some((Point::ORIGIN, Vec2::new(-20.0, -20.0))),
                    Some((Point::new(40.0, 0.0), Vec2::new(20.0, -20.0))),
                ],
            );
            let curve = Rect::new(13.0, 6.0, 15.0, 9.0);
            assert!(shaft.touches(curve, 0.0, &work).unwrap());
            assert!(
                !shaft
                    .touches(curve + Vec2::new(0.0, 18.0), 0.0, &work)
                    .unwrap()
            );
            assert_eq!(
                shaft.svg_length(&work).unwrap(),
                super::super::super::svg_path_length_from_d(data)
            );
        }
    }
}
