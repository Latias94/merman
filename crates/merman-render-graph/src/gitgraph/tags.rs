use std::f64::consts::{FRAC_1_SQRT_2, SQRT_2};

use euclid::{
    default::{Box2D, Point2D, Vector2D},
    point2, vec2,
};
use merman_render_core::text::{TextMeasurer, TextStyle};

use super::{GitGraphNativeStyle, layout::COMMIT_RADIUS};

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

    pub(super) fn lr_right_edge(self, commit_x: f64) -> f64 {
        commit_x + self.width / 2.0 + PADDING_X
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

    pub(super) fn vertical_outline(self, origin: Point2D<f64>) -> [Point2D<f64>; 6] {
        let notch_x = origin.x + TAG_NOTCH;
        let right_x = notch_x + self.width + PADDING_X;
        let top = origin.y - self.height / 2.0 - PADDING_Y;
        let bottom = origin.y + self.height / 2.0 + PADDING_Y;
        [
            point2(origin.x, origin.y + PADDING_Y),
            point2(origin.x, origin.y - PADDING_Y),
            point2(notch_x, top),
            point2(right_x, top),
            point2(right_x, bottom),
            point2(notch_x, bottom),
        ]
    }

    pub(super) fn native_vertical_translation(
        self,
        theme: &GitGraphNativeStyle,
        commit_offset: f64,
        index: usize,
    ) -> Vector2D<f64> {
        let near_corner = self.vertical_near_corner();
        let first_x =
            VERTICAL_TAG_TRANSLATION.max(COMMIT_RADIUS + theme.stroke_width - near_corner);
        // A horizontal step projects onto the tag's 45-degree normal.
        let x = first_x + index as f64 * self.stack_step(theme.stroke_width) * SQRT_2;
        let y = VERTICAL_TAG_TRANSLATION
            .max(commit_offset + (theme.tag_stroke_clearance() + PADDING_Y) - near_corner);
        vec2(x, y)
    }

    pub(super) fn native_vertical_stack_bounds(
        self,
        theme: &GitGraphNativeStyle,
        commit_offset: f64,
        count: usize,
    ) -> Box2D<f64> {
        let first = self.native_vertical_translation(theme, commit_offset, 0);
        let last = self.native_vertical_translation(theme, commit_offset, count.saturating_sub(1));
        // Project the same outline the SVG rotates, relative to the commit center.
        let mut bounds = Box2D::from_points(self.vertical_outline(Point2D::origin()).map(|p| {
            point2(
                first.x + (p.x - p.y) * FRAC_1_SQRT_2,
                first.y - commit_offset + (p.x + p.y) * FRAC_1_SQRT_2,
            )
        }));
        bounds.max.x += last.x - first.x;
        bounds
    }
}
