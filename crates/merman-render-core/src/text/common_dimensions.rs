//! Measurement of Mermaid's body-attached calculateTextDimensions probe.

use super::{TextMeasurer, TextStyle};

pub const MERMAID_CREATE_TEXT_DEFAULT_WIDTH_PX: f64 = 200.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MermaidTextDimensions {
    pub width: i64,
    pub height: i64,
    pub line_height: i64,
}

fn try_measure_mermaid_text_dimensions_for_family<E>(
    measurer: &dyn TextMeasurer,
    text: &str,
    style: &TextStyle,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
    on_invalid: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<MermaidTextDimensions, E> {
    if text.is_empty() {
        return Ok(MermaidTextDimensions::default());
    }

    let mut dimensions = MermaidTextDimensions::default();
    for line in super::split_mermaid_common_br_lines(text) {
        checkpoint()?;
        let measured_line = if line.is_empty() { "\u{200b}" } else { line };
        checkpoint()?;
        let measured = measurer.measure_mermaid_calculate_text_dimensions(measured_line, style);
        checkpoint()?;
        if !measured.width.is_finite()
            || measured.width < 0.0
            || !measured.height.is_finite()
            || measured.height < 0.0
        {
            on_invalid()?;
        }
        let width = measured.width.max(0.0).round();
        let height = measured.height.max(0.0).round();
        if width >= i64::MAX as f64 || height >= i64::MAX as f64 {
            on_invalid()?;
        }
        let width = width as i64;
        let height = height as i64;
        dimensions.width = dimensions.width.max(width);
        dimensions.height = match dimensions.height.checked_add(height) {
            Some(total) => total,
            None => {
                on_invalid()?;
                i64::MAX
            }
        };
        dimensions.line_height = dimensions.line_height.max(height);
    }
    Ok(dimensions)
}

fn try_measure_mermaid_text_dimensions<E>(
    measurer: &dyn TextMeasurer,
    text: &str,
    configured_style: &TextStyle,
    checkpoint: &mut impl FnMut() -> std::result::Result<(), E>,
    on_invalid: &mut impl FnMut() -> std::result::Result<(), E>,
) -> std::result::Result<MermaidTextDimensions, E> {
    let mut sans_style = configured_style.clone();
    sans_style.font_family = Some("sans-serif".to_string());

    let sans = try_measure_mermaid_text_dimensions_for_family(
        measurer,
        text,
        &sans_style,
        checkpoint,
        on_invalid,
    )?;
    let configured = try_measure_mermaid_text_dimensions_for_family(
        measurer,
        text,
        configured_style,
        checkpoint,
        on_invalid,
    )?;

    if sans.width > configured.width
        && sans.height > configured.height
        && sans.line_height > configured.line_height
    {
        Ok(sans)
    } else {
        Ok(configured)
    }
}

/// Mirrors Mermaid's shared `calculateTextDimensions` utility.
pub fn measure_mermaid_text_dimensions(
    measurer: &dyn TextMeasurer,
    text: &str,
    configured_style: &TextStyle,
) -> MermaidTextDimensions {
    let mut checkpoint = || Ok::<(), std::convert::Infallible>(());
    match try_measure_mermaid_text_dimensions(
        measurer,
        text,
        configured_style,
        &mut checkpoint,
        &mut || Ok(()),
    ) {
        Ok(dimensions) => dimensions,
        Err(error) => match error {},
    }
}

#[cfg(feature = "svg-output")]
pub fn measure_mermaid_text_dimensions_with_checkpoint(
    measurer: &dyn TextMeasurer,
    text: &str,
    configured_style: &TextStyle,
    mut checkpoint: impl FnMut() -> crate::Result<()>,
) -> crate::Result<MermaidTextDimensions> {
    try_measure_mermaid_text_dimensions(
        measurer,
        text,
        configured_style,
        &mut checkpoint,
        &mut || Ok(()),
    )
}

/// Measures Mermaid's Class and Requirement label width, rounded before adding 50px.
#[cfg(feature = "svg-output")]
pub fn measure_mermaid_padded_text_width(
    measurer: &dyn TextMeasurer,
    text: &str,
    configured_style: &TextStyle,
) -> crate::Result<i64> {
    let invalid_dimension = || crate::Error::InvalidModel {
        message:
            "Mermaid text dimensions must be finite, non-negative, and within the padded i64 range"
                .to_owned(),
    };
    let dimensions = try_measure_mermaid_text_dimensions(
        measurer,
        text,
        configured_style,
        &mut || Ok(()),
        &mut || Err(invalid_dimension()),
    )?;
    dimensions
        .width
        .checked_add(50)
        .ok_or_else(invalid_dimension)
}

#[cfg(all(test, feature = "svg-output"))]
mod tests {
    use super::*;
    use crate::text::TextMetrics;

    #[test]
    fn padded_width_rejects_invalid_raw_widths_and_heights() {
        struct RawDimensions(f64, f64);

        impl TextMeasurer for RawDimensions {
            fn measure(&self, _: &str, _: &TextStyle) -> TextMetrics {
                TextMetrics {
                    width: self.0,
                    height: self.1,
                    line_count: 1,
                }
            }

            fn measure_mermaid_calculate_text_dimensions(
                &self,
                text: &str,
                style: &TextStyle,
            ) -> TextMetrics {
                self.measure(text, style)
            }
        }

        let style = TextStyle::default();
        for invalid in [-0.1, f64::NEG_INFINITY, f64::INFINITY, f64::NAN] {
            for measurer in [RawDimensions(invalid, 10.0), RawDimensions(12.0, invalid)] {
                assert!(matches!(
                    measure_mermaid_padded_text_width(&measurer, "label", &style),
                    Err(crate::Error::InvalidModel { .. })
                ));
            }
        }
        assert_eq!(
            measure_mermaid_padded_text_width(&RawDimensions(12.5, 10.0), "label", &style).unwrap(),
            63
        );
    }
}
