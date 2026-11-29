use std::f64::consts::{FRAC_1_SQRT_2, SQRT_2};

use merman_render_core::text::{TextMeasurer, TextStyle};

use super::layout::COMMIT_RADIUS;

pub(super) const PADDING_X: f64 = 4.0;
pub(super) const PADDING_Y: f64 = 2.0;
pub(super) const TAG_NOTCH: f64 = 10.0;
pub(super) const TAG_STACK_STEP: f64 = 20.0;
pub(super) const LR_TAG_OFFSET: f64 = 19.2;
pub(super) const VERTICAL_TAG_TRANSLATION: f64 = 12.0;

pub(super) fn gitgraph_commit_tag_label_width_px(
    measurer: &dyn TextMeasurer,
    text: &str,
    style: &TextStyle,
) -> f64 {
    measurer
        .measure_svg_raw_text_bbox_width_px(text, style)
        .max(0.0)
}

pub(super) fn gitgraph_commit_tag_label_height_px(
    measurer: &dyn TextMeasurer,
    text: &str,
    style: &TextStyle,
) -> f64 {
    if text.trim_end().is_empty() {
        return 0.0;
    }
    if style.font_size <= 10.0 {
        return measurer
            .measure_svg_simple_text_bbox_height_px(text, style)
            .max(0.0);
    }
    measurer
        .measure_svg_tspan_text_bbox_height_px(text, style)
        .max(0.0)
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct GitGraphTagSize {
    pub(super) width: f64,
    pub(super) height: f64,
}

impl GitGraphTagSize {
    pub(super) fn measure(measurer: &dyn TextMeasurer, text: &str, style: &TextStyle) -> Self {
        Self {
            width: gitgraph_commit_tag_label_width_px(measurer, text, style),
            height: gitgraph_commit_tag_label_height_px(measurer, text, style),
        }
    }

    pub(super) fn union(self, other: Self) -> Self {
        Self {
            width: self.width.max(other.width),
            height: self.height.max(other.height),
        }
    }

    pub(super) fn lr_tip_offset(self) -> f64 {
        self.width / 2.0 + PADDING_X / 2.0
    }

    pub(super) fn lr_vertical_offset(self, stroke: f64) -> f64 {
        LR_TAG_OFFSET.max(COMMIT_RADIUS + self.height / 2.0 + PADDING_Y + stroke)
    }

    pub(super) fn stack_step(self, stroke: f64) -> f64 {
        TAG_STACK_STEP.max(self.height + 3.0 * PADDING_Y + stroke)
    }

    fn vertical_near_corner(self) -> f64 {
        (-PADDING_Y).min(TAG_NOTCH - self.height / 2.0 - PADDING_Y) * FRAC_1_SQRT_2
    }

    pub(super) fn vertical_translation_x(self, stroke: f64, index: usize) -> f64 {
        let first =
            VERTICAL_TAG_TRANSLATION.max(COMMIT_RADIUS + stroke - self.vertical_near_corner());
        // A horizontal step projects onto the tag's 45-degree normal.
        first + index as f64 * self.stack_step(stroke) * SQRT_2
    }

    pub(super) fn vertical_translation_y(self, commit_offset: f64, clearance: f64) -> f64 {
        VERTICAL_TAG_TRANSLATION.max(commit_offset + clearance - self.vertical_near_corner())
    }

    pub(super) fn vertical_right_reach(self, stroke: f64, count: usize) -> f64 {
        let right_in_rotation = TAG_NOTCH + self.width + PADDING_X + self.height / 2.0 + PADDING_Y;
        self.vertical_translation_x(stroke, count.saturating_sub(1))
            + right_in_rotation * FRAC_1_SQRT_2
    }
}
