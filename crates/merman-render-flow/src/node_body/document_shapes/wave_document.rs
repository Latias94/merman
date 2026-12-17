//! Flowchart v2 wave-edged rectangle.

use merman_render_core::svg_output::SvgOutput;

#[cfg(feature = "rough-svg")]
use super::super::NodeBodyGeometry;
use super::super::{NodeBodySvg, OuterPathBody, OuterPathTranslation};
use super::{DocumentLabelOffset, SINE_WAVE_POINT_COUNT, full_sine_wave_points};

pub struct WaveDocumentBody {
    label_width: f64,
    label_height: f64,
    padding: f64,
    width: f64,
    height: f64,
    wave_amplitude: f64,
}

impl WaveDocumentBody {
    pub(crate) const OUTLINE_POINTS: usize = SINE_WAVE_POINT_COUNT + 3;

    pub fn from_label(label_width: f64, label_height: f64, padding: f64, neo: bool) -> Self {
        let padding_x = if neo { 16.0 } else { padding };
        let padding_y = if neo { 12.0 } else { padding };
        // Use label dimensions because the layout box already includes the wave.
        let w = (label_width + 2.0 * padding_x).max(0.0);
        let h = (label_height + 2.0 * padding_y).max(0.0);
        let wave_amplitude = if neo { h / 4.0 } else { h / 8.0 };
        Self {
            label_width,
            label_height,
            padding,
            width: w,
            height: h,
            wave_amplitude,
        }
    }

    pub(crate) fn points(&self) -> Vec<(f64, f64)> {
        let w = self.width;
        let final_h = self.height + self.wave_amplitude;

        // Mermaid keeps a minimum width (14px) for wave edged rectangles.
        let min_width = 14.0;
        let extra_w = ((min_width - w).max(0.0)) / 2.0;

        let mut points = Vec::with_capacity(Self::OUTLINE_POINTS);
        points.push((-w / 2.0 - extra_w, final_h / 2.0));
        points.extend(full_sine_wave_points(
            -w / 2.0 - extra_w,
            final_h / 2.0,
            w / 2.0 + extra_w,
            final_h / 2.0,
            self.wave_amplitude,
            0.8,
        ));
        points.push((w / 2.0 + extra_w, -final_h / 2.0));
        points.push((-w / 2.0 - extra_w, -final_h / 2.0));

        points
    }

    pub(crate) fn translation(&self) -> f64 {
        -self.wave_amplitude / 2.0
    }

    pub(crate) fn label_offset(&self) -> DocumentLabelOffset {
        DocumentLabelOffset {
            dx: -self.width / 2.0 + self.padding + self.label_width / 2.0,
            dy: -self.height / 2.0 + self.padding - self.wave_amplitude + self.label_height / 2.0,
        }
    }

    fn path(&self) -> OuterPathBody {
        OuterPathBody::from_points(&self.points(), OuterPathTranslation::Y(self.translation()))
    }

    pub fn write(self, out: &mut impl SvgOutput, body: NodeBodySvg<'_>) -> DocumentLabelOffset {
        self.path().write(out, body);
        self.label_offset()
    }

    #[cfg(feature = "rough-svg")]
    pub fn advance_rough_geometry(self, geometry: NodeBodyGeometry<'_>) {
        self.path().advance_rough_geometry(geometry);
    }
}
