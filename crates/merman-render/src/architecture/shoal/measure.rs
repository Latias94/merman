use super::super::labels::{
    SvgLine, architecture_svg_text_terminal_bounds_with_rows, svg_lines_have_visible_text,
    svg_service_title_bounds, wrap_svg_words_to_lines_with_charge,
};
use crate::Result;
use crate::graph_layout::ir::{Point, Size};
use crate::layout_work::OperationLayoutWorkControl;
use crate::model::{Bounds, LayoutLabel};
use crate::text::{TextMeasurer, TextStyle};

pub(super) const TEXT_CLEARANCE: f64 = 6.0;

#[derive(Debug)]
pub(crate) struct ArchitectureShoalText {
    pub(crate) lines: Vec<SvgLine>,
    pub(crate) bounds: Bounds,
}

impl ArchitectureShoalText {
    pub(super) fn centered(
        source: Option<&str>,
        wrap: f64,
        measurer: &dyn TextMeasurer,
        style: &TextStyle,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Option<Self>> {
        Self::measure(source, wrap, measurer, style, work, |lines| {
            svg_service_title_bounds(lines, measurer, style)
        })
    }

    pub(super) fn start(
        source: Option<&str>,
        wrap: f64,
        measurer: &dyn TextMeasurer,
        style: &TextStyle,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Option<(Self, Vec<f64>)>> {
        let mut row_widths = Vec::new();
        let text = Self::measure(source, wrap, measurer, style, work, |lines| {
            svg_lines_have_visible_text(lines, style.font_size).then(|| {
                architecture_svg_text_terminal_bounds_with_rows(
                    lines,
                    0.0,
                    0.0,
                    measurer,
                    style,
                    |width| {
                        row_widths.push(width);
                    },
                )
            })
        })?;
        Ok(text.map(|text| (text, row_widths)))
    }

    fn measure(
        source: Option<&str>,
        wrap: f64,
        measurer: &dyn TextMeasurer,
        style: &TextStyle,
        work: &mut OperationLayoutWorkControl,
        ink_bounds: impl FnOnce(&[SvgLine]) -> Option<Bounds>,
    ) -> Result<Option<Self>> {
        let Some(source) = source.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let lines = wrap_svg_words_to_lines_with_charge(source, wrap, measurer, style, |units| {
            work.charge_adapter(units)
        })?;
        Ok(ink_bounds(&lines).map(|bounds| Self { lines, bounds }))
    }

    pub(super) fn size(&self) -> Size {
        Size {
            width: self.bounds.max_x - self.bounds.min_x,
            height: self.bounds.max_y - self.bounds.min_y,
        }
    }

    pub(crate) fn bounds_at(&self, anchor: Point) -> Bounds {
        Bounds {
            min_x: anchor.x + self.bounds.min_x,
            max_x: anchor.x + self.bounds.max_x,
            min_y: anchor.y + self.bounds.min_y,
            max_y: anchor.y + self.bounds.max_y,
        }
    }

    pub(crate) fn centered_at(&self, label: &LayoutLabel) -> Point {
        Point {
            x: label.x - (self.bounds.min_x + self.bounds.max_x) * 0.5,
            y: label.y - (self.bounds.min_y + self.bounds.max_y) * 0.5,
        }
    }

    pub(super) fn checked_retained_bytes(
        &self,
        work: &OperationLayoutWorkControl,
    ) -> Result<usize> {
        let mut bytes = work.checked_mul(self.lines.capacity(), size_of::<SvgLine>())?;
        for line in &self.lines {
            bytes = work.checked_add(
                bytes,
                work.checked_mul(line.capacity(), size_of::<super::super::labels::SvgWord>())?,
            )?;
            for word in line {
                bytes = work.checked_add(bytes, word.content.capacity())?;
            }
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy};
    use crate::text::TextMetrics;
    use merman_model::{OperationControl, OperationPhase};
    use std::cell::Cell;
    use std::sync::Arc;

    #[test]
    fn shoal_architecture_text_wrap_observes_layout_cancellation_after_probe() {
        struct CancelOnProbe<'a> {
            control: &'a OperationControl,
            calls: Cell<usize>,
        }

        impl TextMeasurer for CancelOnProbe<'_> {
            fn measure(&self, _: &str, _: &TextStyle) -> TextMetrics {
                panic!("wrap cancellation must precede ink measurement");
            }

            fn measure_svg_text_computed_length_px(&self, _: &str, _: &TextStyle) -> f64 {
                self.calls.set(self.calls.get() + 1);
                self.control.cancel();
                100.0
            }
        }

        let control = OperationControl::new();
        let meter = OperationWorkMeter::new_with_control(
            RenderResourcePolicy::unbounded_for_trusted_input(),
            control.clone(),
        );
        let measurer = CancelOnProbe {
            control: &control,
            calls: Cell::new(0),
        };
        let error = OperationLayoutWorkControl::scope(Arc::new(meter), |work| {
            ArchitectureShoalText::centered(
                Some("Long service label"),
                20.0,
                &measurer,
                &TextStyle::default(),
                work,
            )
        })
        .unwrap_err();
        assert!(
            matches!(error, crate::Error::Cancelled(cancelled) if cancelled.phase == OperationPhase::Layout)
        );
        assert_eq!(measurer.calls.get(), 1);
    }
}
