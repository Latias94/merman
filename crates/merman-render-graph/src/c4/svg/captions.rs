use kurbo::{BezPath, ParamCurve, Rect};
use merman_render_core::{
    Error, Result,
    resources::OperationWorkMeter,
    svg_output::cutout::{CaptionCutouts, marker_overlaps},
};

// The reserve covers the complete 10-by-10 C4 arrow and its outline at any angle.
const MARKER_REACH: f64 = 12.0;

pub(super) struct CaptionIndex(CaptionCutouts);

#[derive(Default)]
pub(super) struct ShaftCutouts {
    pub(super) holes: Vec<Rect>,
    pub(super) separate_markers: [bool; 2],
}

impl CaptionIndex {
    pub(super) fn new(
        captions: impl Iterator<Item = Rect>,
        work: &OperationWorkMeter,
    ) -> Result<Self> {
        CaptionCutouts::new(captions, work).map(Self)
    }

    pub(super) fn for_shaft(
        &self,
        path: &str,
        outset: f64,
        work: &OperationWorkMeter,
    ) -> Result<ShaftCutouts> {
        if self.0.is_empty() {
            return Ok(ShaftCutouts::default());
        }
        work.charge_emit_work(path.len().div_ceil(16))?;
        let path = BezPath::from_svg(path).map_err(|error| Error::InvalidModel {
            message: format!("c4: invalid canonical shaft: {error}"),
        })?;
        let holes = self.0.path_holes(&path, outset, work)?;
        let separate_markers = if holes.is_empty() {
            [false; 2]
        } else {
            let mut segments = path.segments();
            let first = segments.next();
            let last = segments.last().or(first);
            [first.map(|s| s.start()), last.map(|s| s.end())]
                .map(|end| end.is_some_and(|point| marker_overlaps(&holes, point, MARKER_REACH)))
        };
        Ok(ShaftCutouts {
            holes,
            separate_markers,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_render_core::resources::RenderResourcePolicy;

    #[test]
    fn curved_shaft_only_cuts_captions_it_reaches() {
        let hit = Rect::new(6.0, 2.0, 9.0, 3.0);
        let miss = Rect::new(0.0, 8.0, 2.0, 10.0);
        let work = OperationWorkMeter::new(RenderResourcePolicy::constrained());
        let index = CaptionIndex::new([hit, miss].into_iter(), &work).unwrap();
        let cutouts = index.for_shaft("M0 0Q10 0 10 10", 0.0, &work).unwrap();
        assert_eq!(cutouts.holes, [hit]);
    }
}
