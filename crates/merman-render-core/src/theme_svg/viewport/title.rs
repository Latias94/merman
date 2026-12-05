use super::{TitleExtents, invalid_bounds};
use crate::{
    Result,
    entities::decode_mermaid_entities_for_render_text,
    resources::OperationWorkMeter,
    text::{
        TextMeasurer, TextStyle, WrapMode, svg_text_vertical_extents_px,
        svg_title_bbox_vertical_extents_px, try_measure_wrapped_text,
    },
};

#[cfg(feature = "theme-svg")]
use crate::{
    number_format::canonical_number as number,
    svg_output::SvgOutput,
    xml::{escape_attr_display, escape_xml_raw_into},
};

/// Lines and paint extents measured for the same title that the emitter will write.
pub struct MeasuredTitle {
    lines: Vec<String>,
    widths: Vec<f64>,
    row_step: f64,
    extents: TitleExtents,
}

impl MeasuredTitle {
    #[inline(never)]
    pub fn prepare(
        title: &str,
        style: &TextStyle,
        max_width: Option<f64>,
        measurer: &dyn TextMeasurer,
        work: &OperationWorkMeter,
    ) -> Result<Self> {
        work.charge_emit_work(title.len())?;
        let max_width = match max_width {
            Some(width) if !width.is_finite() => return Err(invalid_bounds()),
            Some(width) => Some(width.max(1.0)),
            None => None,
        };
        let title = decode_mermaid_entities_for_render_text(title);
        let measure_row = |row: &str, style: &TextStyle| -> Result<f64> {
            work.charge_emit_work(row.len().saturating_add(1))?;
            let (left, right) = measurer.measure_svg_title_bbox_x(row, style);
            if !left.is_finite() || !right.is_finite() || left < 0.0 || right < 0.0 {
                return Err(invalid_bounds());
            }
            // Centered rows can have unequal left and right ink overhangs.
            Ok(2.0 * left.max(right))
        };
        let wrapped = try_measure_wrapped_text(
            &title,
            style,
            max_width,
            WrapMode::SvgLikeSingleRun,
            0.0,
            measure_row,
        )?;
        let (lines, width) = (wrapped.lines, wrapped.metrics.width);
        if !width.is_finite() || width < 0.0 {
            return Err(invalid_bounds());
        }
        let fallback = svg_title_bbox_vertical_extents_px(style);
        let (mut ascent, mut descent) = (0.0_f64, 0.0_f64);
        let mut widths = Vec::with_capacity(lines.len());
        for line in &lines {
            work.charge_emit_work(line.len().saturating_add(1))?;
            let (left, right) = measurer.measure_svg_title_bbox_x(line, style);
            if !left.is_finite() || !right.is_finite() || left < 0.0 || right < 0.0 {
                return Err(invalid_bounds());
            }
            widths.push(left + right);
            let (above, below) = svg_text_vertical_extents_px(measurer, line, style, fallback);
            if !above.is_finite() || !below.is_finite() || above < 0.0 || below < 0.0 {
                return Err(invalid_bounds());
            }
            ascent = ascent.max(above.ceil());
            descent = descent.max(below.ceil());
        }
        let row_step = ascent + descent;
        let total_descent = lines.len().saturating_sub(1) as f64 * row_step + descent;
        if !row_step.is_finite() || !total_descent.is_finite() {
            return Err(invalid_bounds());
        }
        Ok(Self {
            extents: TitleExtents {
                left: width / 2.0,
                right: width / 2.0,
                ascent,
                descent: total_descent,
            },
            lines,
            widths,
            row_step,
        })
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn widths(&self) -> &[f64] {
        &self.widths
    }

    pub fn row_step(&self) -> f64 {
        self.row_step
    }

    pub fn extents(&self) -> TitleExtents {
        self.extents
    }

    #[cfg(feature = "theme-svg")]
    pub fn write_text(
        &self,
        out: &mut impl SvgOutput,
        class: &str,
        at: [f64; 2],
        style: &str,
    ) -> Result<()> {
        self.write_text_dyn(out, class, at, style)
    }

    #[inline(never)]
    #[cfg(feature = "theme-svg")]
    fn write_text_dyn(
        &self,
        out: &mut dyn SvgOutput,
        class: &str,
        at: [f64; 2],
        style: &str,
    ) -> Result<()> {
        let [x, y] = at.map(number);
        let _ = write!(
            out,
            r#"<text text-anchor="middle" x="{x}" y="{y}" class="{}""#,
            escape_attr_display(class),
        );
        if !style.is_empty() {
            let _ = write!(out, r#" style="{}""#, escape_attr_display(style));
        }
        self.write_text_length_dyn(out);
        out.push('>');
        self.write_rows_dyn(out, at)?;
        out.push_str("</text>");
        out.checkpoint()
    }

    /// Emit the metrics of a single-line title on the opening `<text>` element.
    #[cfg(feature = "theme-svg")]
    pub fn write_text_length(&self, out: &mut impl SvgOutput) {
        self.write_text_length_dyn(out);
    }

    #[inline(never)]
    #[cfg(feature = "theme-svg")]
    fn write_text_length_dyn(&self, out: &mut dyn SvgOutput) {
        if let [width] = self.widths.as_slice() {
            write_text_length(out, *width);
        }
    }

    #[cfg(feature = "theme-svg")]
    pub fn write_rows(&self, out: &mut impl SvgOutput, at: [f64; 2]) -> Result<()> {
        self.write_rows_dyn(out, at)
    }

    #[inline(never)]
    #[cfg(feature = "theme-svg")]
    fn write_rows_dyn(&self, out: &mut dyn SvgOutput, [x, y]: [f64; 2]) -> Result<()> {
        if let [line] = self.lines.as_slice() {
            escape_xml_raw_into(out, line);
        } else {
            for (index, (line, width)) in self.lines.iter().zip(&self.widths).enumerate() {
                let _ = write!(
                    out,
                    r#"<tspan x="{}" y="{}""#,
                    number(x),
                    number(y + index as f64 * self.row_step),
                );
                write_text_length(out, *width);
                out.push('>');
                escape_xml_raw_into(out, line);
                out.push_str("</tspan>");
                out.checkpoint()?;
            }
        }
        out.checkpoint()
    }
}

#[cfg(feature = "theme-svg")]

fn write_text_length(out: &mut dyn SvgOutput, width: f64) {
    if width.is_finite() && width > 0.0 {
        let _ = write!(
            out,
            r#" textLength="{}" lengthAdjust="spacingAndGlyphs""#,
            number(width),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::DeterministicTextMeasurer;

    #[test]
    fn prepare_splits_newlines_consistently_and_rejects_nan_max_width() {
        let work = OperationWorkMeter::new(Default::default());
        let style = TextStyle::default();
        let measurer = DeterministicTextMeasurer::default();
        assert!(MeasuredTitle::prepare("Title", &style, Some(f64::NAN), &measurer, &work).is_err());
        let unwrapped =
            MeasuredTitle::prepare("Line A\nLine B", &style, None, &measurer, &work).unwrap();
        let wrapped =
            MeasuredTitle::prepare("Line A\nLine B", &style, Some(500.0), &measurer, &work)
                .unwrap();
        assert_eq!(unwrapped.lines, wrapped.lines);
        assert_eq!(unwrapped.lines.len(), 2);
    }
}
