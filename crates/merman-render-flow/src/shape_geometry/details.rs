use kurbo::{Rect, Size};

use crate::{node_geometry::flowchart_brace_content_dimensions, shapes::FlowchartShape};

#[derive(Clone, Copy)]
pub(crate) struct BandFrame {
    pub(crate) bounds: Rect,
    pub(crate) band: f64,
    pub(crate) radius: f64,
}

pub(crate) const CONSOLE_PROMPT: &str = ">_";
pub(crate) const CONSOLE_FONT_SIZE: f64 = 14.0;
pub(crate) const BROWSER_DOT_RADIUS: f64 = 2.5;
pub(crate) const BROWSER_ADDRESS_RADIUS: f64 = 3.0;

impl BandFrame {
    pub(crate) fn new(size: Size, label: Size, padding: f64, browser: bool) -> Self {
        let padding = padding.max(0.0);
        let band = if browser { 18.0 } else { 20.0 };
        let width = (label.width + 2.0 * padding)
            .max(size.width.max(0.0))
            .max(90.0);
        let height = (label.height + 2.0 * padding + band).max(size.height.max(0.0));
        Self {
            bounds: Rect::from_center_size((0.0, 0.0), (width, height)),
            band,
            radius: 12.0,
        }
    }

    pub(crate) fn label_y(self) -> f64 {
        self.bounds.y0 + self.band + (self.bounds.height() - self.band) / 2.0
    }

    pub(crate) fn divider_y(self) -> f64 {
        self.bounds.y0 + self.band
    }

    pub(crate) fn browser_dots(self) -> [[f64; 2]; 3] {
        [0.0, 1.0, 2.0].map(|index| {
            [
                self.bounds.x0 + 12.0 + index * 9.0,
                self.bounds.y0 + self.band / 2.0,
            ]
        })
    }

    pub(crate) fn address(self) -> [f64; 4] {
        [
            self.bounds.x0 + 44.0,
            self.bounds.y0 + 4.0,
            (self.bounds.width() - 56.0).max(10.0),
            self.band - 8.0,
        ]
    }

    pub(crate) fn prompt(self) -> [f64; 2] {
        [self.bounds.x0 + 12.0, self.bounds.y0 + 16.0]
    }
}

#[derive(Clone, Copy)]
pub(crate) struct BucketGeometry {
    pub(crate) width: f64,
    pub(crate) ry: f64,
    pub(crate) top: f64,
    pub(crate) bottom: f64,
}

impl BucketGeometry {
    pub(crate) fn new(size: Size, label: Size, padding: f64) -> Self {
        let padding = padding.max(0.0);
        let width = (label.width + 2.0 * padding)
            .max(size.width.max(0.0))
            .max(80.0);
        let ry = (width * 0.08).clamp(5.0, 12.0);
        let height = (label.height + 2.0 * padding + ry).max(size.height.max(0.0));
        Self {
            width,
            ry,
            top: -height / 2.0 + ry,
            bottom: height / 2.0,
        }
    }

    pub(crate) fn bottom_width(self) -> f64 {
        self.width * 0.72
    }

    pub(crate) fn label_y(self) -> f64 {
        self.top + (self.bottom - self.top) / 2.0
    }
}

pub(crate) fn folder_geometry(size: Size, label: Size, padding: f64) -> ([(f64, f64); 6], f64) {
    let padding = padding.max(0.0);
    let width = (label.width + 2.0 * padding)
        .max(90.0)
        .max(size.width.max(0.0));
    let content_height = label.height + 2.0 * padding;
    let tab_height = (content_height * 0.16).clamp(8.0, 14.0);
    let total_height = (content_height + tab_height).max(size.height.max(0.0));
    let tab_height = tab_height.min(total_height);
    let tab_width = (width * 0.38).max(28.0);
    let top = -total_height / 2.0;
    (
        [
            (-width / 2.0, top),
            (-width / 2.0 + tab_width, top),
            (-width / 2.0 + tab_width, top + tab_height),
            (width / 2.0, top + tab_height),
            (width / 2.0, total_height / 2.0),
            (-width / 2.0, total_height / 2.0),
        ],
        top + tab_height + (total_height - tab_height) / 2.0,
    )
}

pub(crate) const INDICATOR_ROW_HEIGHT: f64 = 20.0;
pub(crate) const COLLAPSED_RADIUS: f64 = 8.0;
pub(crate) const COLLAPSED_AGENTFLOW_RADIUS: f64 = 10.0;
pub(crate) const INDICATOR_X: [f64; 3] = [-10.0, 0.0, 10.0];
pub(crate) const INDICATOR_RADIUS: f64 = 2.5;

#[derive(Clone, Copy)]
pub(crate) struct CollapsedFrame {
    pub(crate) width: f64,
    pub(crate) height: f64,
    pub(crate) left: f64,
    pub(crate) top: f64,
    pub(crate) separator_y: f64,
    pub(crate) label_y: f64,
}

impl CollapsedFrame {
    pub(crate) fn new(size: Size, label: Size) -> Self {
        let padding = 8.0;
        let gap = 8.0;
        let width = (label.width + padding * 2.0)
            .max(80.0)
            .max(size.width.max(0.0));
        let height =
            (label.height + gap + INDICATOR_ROW_HEIGHT + padding * 2.0).max(size.height.max(0.0));
        let left = -width / 2.0;
        let top = -height / 2.0;
        let separator_y = top + padding + label.height + gap;
        Self {
            width,
            height,
            left,
            top,
            separator_y,
            label_y: -(gap + INDICATOR_ROW_HEIGHT) / 2.0,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum BraceLeg {
    Point((f64, f64)),
    Arc {
        x: f64,
        y: f64,
        samples: usize,
        start: f64,
        end: f64,
    },
}

pub(crate) struct BraceStroke {
    pub(crate) legs: [BraceLeg; 6],
    pub(crate) negate: bool,
}

pub(crate) struct BraceGeometry {
    pub(crate) group_tx: f64,
    pub(crate) label_dx: f64,
    pub(crate) radius: f64,
    pub(crate) strokes: [Option<BraceStroke>; 2],
}

pub(crate) fn brace_geometry(
    shape: FlowchartShape,
    label: Size,
    padding: f64,
    neo: bool,
) -> BraceGeometry {
    let name = match shape {
        FlowchartShape::BraceLeft => "brace-l",
        FlowchartShape::BraceRight => "brace-r",
        FlowchartShape::Braces => "braces",
        _ => unreachable!("only braces use brace geometry"),
    };
    let (width, height) =
        flowchart_brace_content_dimensions(name, label.width, label.height, padding.max(0.0), neo);
    let radius = (height * 0.1).max(5.0);
    let (group_tx, label_dx) = match shape {
        FlowchartShape::BraceLeft => (radius, (label.width - width) / 2.0 + radius),
        FlowchartShape::BraceRight => (-radius, 0.0),
        _ => (radius - radius / 4.0, 0.0),
    };
    let arc = |x, y, samples, start, end| BraceLeg::Arc {
        x,
        y,
        samples,
        start,
        end,
    };
    let point = |x, y| BraceLeg::Point((x, y));
    let half_w = width / 2.0;
    let half_h = height / 2.0;
    let left = BraceStroke {
        legs: [
            arc(half_w, -half_h, 30, -90.0, 0.0),
            point(-half_w - radius, radius),
            arc(half_w + radius * 2.0, -radius, 20, -180.0, -270.0),
            arc(half_w + radius * 2.0, radius, 20, -90.0, -180.0),
            point(-half_w - radius, -half_h),
            arc(half_w, half_h, 20, 0.0, 90.0),
        ],
        negate: true,
    };
    let strokes = match shape {
        FlowchartShape::Braces => {
            let opposing = BraceStroke {
                legs: [
                    arc(-half_w + radius + radius / 2.0, -half_h, 20, -90.0, -180.0),
                    point(half_w - radius / 2.0, radius),
                    arc(-half_w - radius / 2.0, -radius, 20, 0.0, 90.0),
                    arc(-half_w - radius / 2.0, radius, 20, -90.0, 0.0),
                    point(half_w - radius / 2.0, -radius),
                    arc(-half_w + radius + radius / 2.0, half_h, 30, -180.0, -270.0),
                ],
                negate: true,
            };
            [Some(opposing), Some(left)]
        }
        FlowchartShape::BraceRight => {
            let right = BraceStroke {
                legs: [
                    arc(half_w, -half_h, 20, -90.0, 0.0),
                    point(half_w + radius, -radius),
                    arc(half_w + radius * 2.0, -radius, 20, -180.0, -270.0),
                    arc(half_w + radius * 2.0, radius, 20, -90.0, -180.0),
                    point(half_w + radius, half_h),
                    arc(half_w, half_h, 20, 0.0, 90.0),
                ],
                negate: false,
            };
            [Some(right), None]
        }
        _ => [Some(left), None],
    };
    BraceGeometry {
        group_tx,
        label_dx,
        radius,
        strokes,
    }
}

pub(crate) struct WindowPaneGeometry {
    pub(crate) offset: f64,
    pub(crate) left: f64,
    pub(crate) top: f64,
    pub(crate) right: f64,
    pub(crate) bottom: f64,
    pub(crate) divider_x: f64,
    pub(crate) divider_y: f64,
}

impl WindowPaneGeometry {
    pub(crate) fn new(size: Size) -> Self {
        let offset = 10.0;
        let width = (size.width.max(1.0) - offset).max(1.0);
        let height = (size.height.max(1.0) - offset).max(1.0);
        let x = -width / 2.0;
        let y = -height / 2.0;
        Self {
            offset,
            left: x - offset,
            top: y - offset,
            right: x + width,
            bottom: y + height,
            divider_x: x,
            divider_y: y,
        }
    }
}

pub(crate) struct TriangleGeometry {
    pub(crate) width: f64,
    pub(crate) height: f64,
    pub(crate) points: [(f64, f64); 3],
}

impl TriangleGeometry {
    pub(crate) fn new(label: Size, padding: f64, neo: bool, inverted: bool) -> Self {
        let width = label.width + if neo { 2.0 * padding } else { padding } + label.height;
        let height = if inverted { width.max(1.0) } else { width };
        Self::from_dimensions(width, height, inverted)
    }

    pub(crate) fn from_dimensions(width: f64, height: f64, inverted: bool) -> Self {
        let points = if inverted {
            [(0.0, -height), (width, -height), (width / 2.0, 0.0)]
        } else {
            [(0.0, 0.0), (width, 0.0), (width / 2.0, -height)]
        };
        Self {
            width,
            height,
            points,
        }
    }

    pub(crate) fn label_y(
        &self,
        label_height: f64,
        padding: f64,
        html: bool,
        bbox_y: f64,
        inverted: bool,
    ) -> f64 {
        if inverted {
            label_height / 2.0 - self.height / 2.0 + padding / 2.0 + bbox_y
        } else {
            let padding_term = if html { padding / 2.0 } else { padding };
            self.height / 2.0 - label_height / 2.0 - padding_term + bbox_y
        }
    }
}

pub(crate) struct ManualInputGeometry {
    pub(crate) height: f64,
    pub(crate) padding_x: f64,
    pub(crate) points: [(f64, f64); 4],
}

impl ManualInputGeometry {
    pub(crate) fn new(label: Size, padding: f64, neo: bool) -> Self {
        let padding_x = if neo { 16.0 } else { padding };
        let padding_y = if neo { 12.0 } else { padding };
        let width = (label.width + 2.0 * padding_x).max(1.0);
        let height = (label.height + 2.0 * padding_y).max(1.0);
        let x = -width / 2.0;
        let y = -height / 2.0;
        let points = [
            (x, y),
            (x, y + height),
            (x + width, y + height),
            (x + width, y - height / 2.0),
        ];
        Self {
            height,
            padding_x,
            points,
        }
    }

    pub(crate) fn label_offset(&self, label_height: f64, padding: f64, bbox_y: f64) -> (f64, f64) {
        (
            -self.padding_x + padding,
            label_height / 2.0 - self.height / 4.0 + padding - bbox_y,
        )
    }
}

pub(crate) fn asset_icon_size(width: Option<f64>, height: Option<f64>) -> f64 {
    height.unwrap_or(48.0).max(width.unwrap_or(48.0))
}

pub(crate) fn icon_circle_diameter(size: f64) -> f64 {
    size * std::f64::consts::SQRT_2 + 20.0 * 2.0
}

pub(crate) fn icon_rect_extent(size: f64, padding: f64) -> f64 {
    size + (padding / 2.0).max(0.0) * 2.0
}

pub(crate) fn asset_label_band(label: Size, has_label: bool, top: bool) -> (Size, f64, f64) {
    if !has_label {
        return (Size::ZERO, 0.0, 0.0);
    }
    let band = Size::new(label.width + 4.0, label.height + 4.0);
    let padding = 8.0;
    let center = if top {
        band.height / 2.0 + padding / 2.0
    } else {
        -band.height / 2.0 - padding / 2.0
    };
    (band, padding, center)
}
