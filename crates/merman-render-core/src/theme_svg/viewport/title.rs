use super::TitleExtents;
use crate::{
    Result,
    entities::decode_mermaid_entities_for_render_text,
    number_format::canonical_number as number,
    resources::OperationWorkMeter,
    svg_output::SvgOutput,
    text::{
        TextMeasurer, TextStyle, WrapMode, svg_text_vertical_extents_px,
        svg_title_bbox_vertical_extents_px, try_measure_wrapped_text_with_line_metrics,
    },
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
    pub fn prepare(
        title: &str,
        style: &TextStyle,
        max_width: Option<f64>,
        measurer: &dyn TextMeasurer,
        work: &OperationWorkMeter,
    ) -> Result<Self> {
        work.charge_emit_work(title.len())?;
        let title = decode_mermaid_entities_for_render_text(title);
        let measure_row = |row: &str, style: &TextStyle| -> Result<_> {
            work.charge_emit_work(row.len().saturating_add(1))?;
            let (left, right) = measurer.measure_svg_title_bbox_x(row, style);
            // Centered rows can have unequal left and right ink overhangs.
            Ok((2.0 * left.max(right), left + right))
        };
        let (lines, widths, width) = if let Some(max_width) = max_width {
            let (wrapped, widths) = try_measure_wrapped_text_with_line_metrics(
                &title,
                style,
                Some(max_width.max(1.0)),
                WrapMode::SvgLikeSingleRun,
                measure_row,
            )?;
            (wrapped.lines, widths, wrapped.metrics.width)
        } else {
            let (width, advance) = measure_row(&title, style)?;
            (vec![title.into_owned()], vec![advance], width)
        };
        let fallback = svg_title_bbox_vertical_extents_px(style);
        let (mut ascent, mut descent) = (0.0_f64, 0.0_f64);
        for line in &lines {
            work.charge_emit_work(line.len().saturating_add(1))?;
            let (above, below) = svg_text_vertical_extents_px(measurer, line, style, fallback);
            ascent = ascent.max(above.ceil());
            descent = descent.max(below.ceil());
        }
        let row_step = ascent + descent;
        Ok(Self {
            extents: TitleExtents {
                left: width / 2.0,
                right: width / 2.0,
                ascent,
                descent: lines.len().saturating_sub(1) as f64 * row_step + descent,
            },
            lines,
            widths,
            row_step,
        })
    }

    pub fn extents(&self) -> TitleExtents {
        self.extents
    }

    pub fn write_text(
        &self,
        out: &mut impl SvgOutput,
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
        self.write_text_length(out);
        out.push('>');
        self.write_rows(out, at)?;
        out.push_str("</text>");
        out.checkpoint()
    }

    /// Emit the metrics of a single-line title on the opening `<text>` element.
    pub fn write_text_length(&self, out: &mut impl SvgOutput) {
        if let [width] = self.widths.as_slice() {
            write_text_length(out, *width);
        }
    }

    pub fn write_rows(&self, out: &mut impl SvgOutput, [x, y]: [f64; 2]) -> Result<()> {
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

fn write_text_length(out: &mut impl SvgOutput, width: f64) {
    if width.is_finite() && width > 0.0 {
        let _ = write!(
            out,
            r#" textLength="{}" lengthAdjust="spacingAndGlyphs""#,
            number(width),
        );
    }
}
