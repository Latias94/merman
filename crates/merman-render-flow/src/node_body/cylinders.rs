//! Body paths for the vertical, tilted, and lined Flowchart cylinders.

use crate::shape_geometry::FlowchartShapeCommand as Command;

#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
use {
    crate::node_body::NodeBodySvg,
    merman_render_core::{
        number_format::canonical_number as fmt, svg_output::SvgOutput, xml::escape_attr,
    },
};

#[cfg(all(
    feature = "canonical-edge-paint",
    any(
        feature = "diagram-agentflow",
        feature = "diagram-flowchart",
        feature = "diagram-swimlane"
    )
))]
use kurbo::{Affine, BezPath};

#[cfg(feature = "rough-svg")]
#[cfg(all(
    feature = "canonical-edge-paint",
    any(
        feature = "diagram-agentflow",
        feature = "diagram-flowchart",
        feature = "diagram-swimlane"
    )
))]
use {
    crate::node_body::NodeBodyGeometry,
    merman_render_core::rough_svg::paths::{
        RoughGeometryTarget, RoughHachure, RoughPathPair, prepare_hachure_svg_path,
        roughjs_prepare_pinned_stroke,
    },
};

#[cfg(feature = "rough-svg")]
#[cfg(all(
    feature = "canonical-edge-paint",
    any(
        feature = "diagram-agentflow",
        feature = "diagram-flowchart",
        feature = "diagram-swimlane"
    )
))]
const RIM_ROUGHNESS: f32 = 0.5;

#[derive(Clone, Copy)]
#[allow(dead_code, reason = "The lean renderer uses the vertical cylinder.")]
enum CylinderShape {
    Vertical,
    Horizontal,
    Lined,
}

/// Prepared cylinder body geometry. Label measurement and emission belong to the caller.
pub struct CylinderBody {
    shape: CylinderShape,
    w: f64,
    h: f64,
    rx: f64,
    ry: f64,
}

impl CylinderBody {
    pub fn vertical(width: f64, height: f64) -> Self {
        Self::from_layout(CylinderShape::Vertical, width, height, 1.0)
    }

    pub(crate) fn vertical_label_offset(node_padding: f64) -> f64 {
        node_padding / 1.5
    }

    pub(crate) fn commands(&self) -> ([Command; 5], [[Command; 2]; 2], usize) {
        let (left, dy) = self.translation();
        let right = left + self.w;
        let arc = |sweep, x, y| Command::arc(self.rx, self.ry, sweep, [x, y]);
        if matches!(self.shape, CylinderShape::Horizontal) {
            let top = dy - self.h;
            return (
                [
                    Command::moveto(left, dy),
                    arc(true, left, top),
                    Command::line(right, top),
                    arc(true, right, dy),
                    Command::Close,
                ],
                [
                    [Command::moveto(right, top), arc(false, right, dy)],
                    [Command::Close; 2],
                ],
                1,
            );
        }
        let top = dy + self.ry;
        let bottom = top + self.h;
        let lower_rim = dy + (self.ry + self.h * 0.1);
        (
            [
                Command::moveto(left, top),
                arc(true, right, top),
                Command::line(right, bottom),
                arc(true, left, bottom),
                Command::Close,
            ],
            [
                [Command::moveto(left, top), arc(false, right, top)],
                [
                    Command::moveto(left, lower_rim),
                    arc(false, right, lower_rim),
                ],
            ],
            if matches!(self.shape, CylinderShape::Lined) {
                2
            } else {
                1
            },
        )
    }

    /// Prepares the lined cylinder and returns its downward label offset.
    #[cfg(any(
        feature = "diagram-agentflow",
        feature = "diagram-flowchart",
        feature = "diagram-swimlane"
    ))]
    pub fn lined(width: f64, height: f64) -> (Self, f64) {
        let body = Self::from_layout(CylinderShape::Lined, width, height, 0.0);
        let label_dy = body.ry;
        (body, label_dy)
    }

    /// Prepares the tilted cylinder from the measured label and returns its horizontal offset.
    #[cfg(any(
        feature = "diagram-agentflow",
        feature = "diagram-flowchart",
        feature = "diagram-swimlane"
    ))]
    pub fn horizontal(
        label_width: f64,
        label_height: f64,
        node_padding: f64,
        neo: bool,
    ) -> (Self, f64) {
        let label_padding = if neo { 12.0 } else { node_padding / 2.0 };
        let h = (label_height + label_padding).max(1.0);
        let ry = h / 2.0;
        let rx = ry / (2.5 + h / 50.0);
        let w = (label_width + rx + label_padding).max(1.0);
        (
            Self {
                shape: CylinderShape::Horizontal,
                w,
                h,
                rx,
                ry,
            },
            -rx,
        )
    }

    fn from_layout(shape: CylinderShape, width: f64, height: f64, min_body_height: f64) -> Self {
        let w = width.max(1.0);
        let rx = w / 2.0;
        let ry = rx / (2.5 + w / 50.0);
        let h = (height.max(1.0) - 2.0 * ry).max(min_body_height);
        Self {
            shape,
            w,
            h,
            rx,
            ry,
        }
    }

    fn translation(&self) -> (f64, f64) {
        match self.shape {
            CylinderShape::Horizontal => (-self.w / 2.0, self.h / 2.0),
            CylinderShape::Vertical | CylinderShape::Lined => {
                (-self.w / 2.0, -(self.h / 2.0 + self.ry))
            }
        }
    }
}

#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
impl CylinderBody {
    #[cfg(feature = "canonical-edge-paint")]
    pub(crate) fn silhouette(&self) -> Option<BezPath> {
        let path = BezPath::from_svg(&self.outer_path()).ok()?;
        Some(Affine::translate(self.translation()) * path)
    }

    #[cfg(feature = "canonical-edge-paint")]
    #[cfg(feature = "rough-svg")]
    pub(crate) fn advance_rough_geometry(&self, geometry: NodeBodyGeometry<'_>) {
        let target = RoughGeometryTarget::Query;
        let _ = prepare_body_paths(&geometry, target, &self.outer_path());
        let _ = roughjs_prepare_pinned_stroke(
            target,
            &self.rim_paths(),
            RIM_ROUGHNESS,
            geometry.work_meter,
            geometry.randomness,
        );
    }

    /// Writes only the balanced shape body using the existing sink and RoughJS state.
    pub fn write(
        self,
        out: &mut impl SvgOutput,
        #[cfg_attr(
            not(all(feature = "canonical-edge-paint", feature = "rough-svg")),
            allow(unused_mut)
        )]
        mut svg: NodeBodySvg<'_>,
        security_level_loose: bool,
    ) {
        let translation = self.translation();
        let label_offset = match self.shape {
            CylinderShape::Horizontal => None,
            CylinderShape::Vertical | CylinderShape::Lined => {
                security_level_loose.then_some(self.ry)
            }
        };
        #[cfg(feature = "rough-svg")]
        #[cfg(feature = "canonical-edge-paint")]
        if svg.geometry.hand_drawn && svg.rough_backing.is_some() {
            let body = self.outer_path();
            let rims = self.rim_paths();
            write_hand_drawn_cylinder(out, &mut svg, [&body, &rims], translation, label_offset);
            return;
        }

        let path_data = self.classic_path();
        let _ = write!(
            out,
            r#"<path d="{}" class="basic label-container outer-path" style="{}""#,
            escape_attr(&path_data),
            escape_attr(svg.style),
        );
        if svg.geometry.hand_drawn {
            let _ = write!(
                out,
                r#" fill="{}" stroke="{}" stroke-width="{}""#,
                escape_attr(svg.fill_color),
                escape_attr(svg.stroke_color),
                fmt(svg.geometry.stroke_width as f64),
            );
        }
        if let Some(offset) = label_offset {
            let _ = write!(out, r#" label-offset-y="{}""#, fmt(offset));
        }
        let _ = write!(
            out,
            r#" transform="translate({},{})"/>"#,
            fmt(translation.0),
            fmt(translation.1),
        );
    }

    fn classic_path(&self) -> String {
        let Self {
            shape,
            w,
            h,
            rx,
            ry,
        } = *self;
        match shape {
            CylinderShape::Vertical => format!(
                "M0,{ry} a{rx},{ry} 0,0,0 {w},0 a{rx},{ry} 0,0,0 {mw},0 l0,{h} a{rx},{ry} 0,0,0 {w},0 l0,{mh}",
                ry = fmt(ry),
                rx = fmt(rx),
                w = fmt(w),
                mw = fmt(-w),
                h = fmt(h),
                mh = fmt(-h),
            ),
            CylinderShape::Horizontal => format!(
                "M0,0 a{rx},{ry} 0,0,1 0,{neg_h} l{w},0 a{rx},{ry} 0,0,1 0,{h} M{w},{neg_h} a{rx},{ry} 0,0,0 0,{h} l{neg_w},0",
                rx = fmt(rx),
                ry = fmt(ry),
                neg_h = fmt(-h),
                w = fmt(w),
                h = fmt(h),
                neg_w = fmt(-w),
            ),
            CylinderShape::Lined => format!(
                "M0,{ry} a{rx},{ry} 0,0,0 {w},0 a{rx},{ry} 0,0,0 -{w},0 l0,{h} a{rx},{ry} 0,0,0 {w},0 l0,-{h} M0,{y2} a{rx},{ry} 0,0,0 {w},0",
                ry = fmt(ry),
                rx = fmt(rx),
                w = fmt(w),
                h = fmt(h),
                y2 = fmt(ry + h * 0.1),
            ),
        }
    }

    #[cfg(feature = "canonical-edge-paint")]
    fn outer_path(&self) -> String {
        let Self {
            shape,
            w,
            h,
            rx,
            ry,
        } = *self;
        if matches!(shape, CylinderShape::Horizontal) {
            return format!(
                "M0,0 a{rx},{ry} 0,0,1 0,{mh} h{w} a{rx},{ry} 0,0,1 0,{h} Z",
                rx = fmt(rx),
                ry = fmt(ry),
                w = fmt(w),
                h = fmt(h),
                mh = fmt(-h),
            );
        }

        format!(
            "M0,{ry} a{rx},{ry} 0,0,1 {w},0 v{h} a{rx},{ry} 0,0,1 {mw},0 Z",
            rx = fmt(rx),
            ry = fmt(ry),
            w = fmt(w),
            h = fmt(h),
            mw = fmt(-w),
        )
    }

    #[cfg(feature = "canonical-edge-paint")]
    #[cfg(feature = "rough-svg")]
    fn rim_paths(&self) -> String {
        if matches!(self.shape, CylinderShape::Horizontal) {
            return format!(
                "M{},{} a{},{} 0,0,0 0,{}",
                fmt(self.w),
                fmt(-self.h),
                fmt(self.rx),
                fmt(self.ry),
                fmt(self.h)
            );
        }
        let mut rims = self.vertical_rim(self.ry);
        if matches!(self.shape, CylinderShape::Lined) {
            rims.push(' ');
            rims.push_str(&self.vertical_rim(self.ry + self.h * 0.1));
        }
        rims
    }

    #[cfg(feature = "canonical-edge-paint")]
    #[cfg(feature = "rough-svg")]
    fn vertical_rim(&self, y: f64) -> String {
        format!(
            "M0,{} a{},{} 0,0,0 {},0",
            fmt(y),
            fmt(self.rx),
            fmt(self.ry),
            fmt(self.w)
        )
    }
}

#[cfg(all(
    feature = "canonical-edge-paint",
    any(
        feature = "diagram-agentflow",
        feature = "diagram-flowchart",
        feature = "diagram-swimlane"
    )
))]
#[cfg(feature = "rough-svg")]
fn prepare_body_paths(
    geometry: &NodeBodyGeometry<'_>,
    target: RoughGeometryTarget,
    body: &str,
) -> Option<RoughPathPair> {
    prepare_hachure_svg_path(
        target,
        body,
        geometry.stroke_width,
        geometry.stroke_dasharray,
        RoughHachure::flowchart_path(true).with_closed_outline(),
        geometry.work_meter,
        geometry.randomness,
    )
}

#[cfg(all(
    feature = "canonical-edge-paint",
    any(
        feature = "diagram-agentflow",
        feature = "diagram-flowchart",
        feature = "diagram-swimlane"
    )
))]
#[cfg(feature = "rough-svg")]
fn write_hand_drawn_cylinder(
    out: &mut impl SvgOutput,
    svg: &mut NodeBodySvg<'_>,
    [body, rims]: [&str; 2],
    (tx, ty): (f64, f64),
    label_offset: Option<f64>,
) {
    let _ = write!(
        out,
        r#"<g class="basic label-container outer-path" transform="translate({},{})" style="{}""#,
        fmt(tx),
        fmt(ty),
        escape_attr(svg.hand_drawn_group_style()),
    );
    if let Some(offset) = label_offset {
        let _ = write!(out, r#" label-offset-y="{}""#, fmt(offset));
    }
    out.push('>');
    let sw = fmt(svg.geometry.stroke_width as f64);
    let paths = svg.timed_rough(|geometry| {
        prepare_body_paths(geometry, RoughGeometryTarget::Svg, body)
            .and_then(|paths| geometry.write_rough_paths(paths))
    });
    if let Some((fill, stroke)) = paths.filter(|(_, stroke)| !stroke.is_empty()) {
        svg.write_hachure(out, body, &fill, 4.0);
        let _ = write!(
            out,
            r#"<path class="merman-rough-outline" d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="{}" style="fill:none !important;stroke:{} !important;stroke-width:{}px !important"/>"#,
            escape_attr(&stroke),
            escape_attr(svg.stroke_color),
            sw,
            escape_attr(svg.geometry.stroke_dasharray),
            escape_attr(svg.stroke_color),
            sw,
        );
    } else {
        let _ = write!(
            out,
            r#"<path d="{}" fill="{}" stroke="{}" stroke-width="{}" stroke-dasharray="{}" style="fill:{} !important;stroke:{} !important;stroke-width:{}px !important"/>"#,
            escape_attr(body),
            escape_attr(svg.fill_color),
            escape_attr(svg.stroke_color),
            sw,
            escape_attr(svg.geometry.stroke_dasharray),
            escape_attr(svg.fill_color),
            escape_attr(svg.stroke_color),
            sw,
        );
    }
    // The open rims use the Rough stroke generator so they do not fill each cap.
    let rough_rims = svg.timed_rough(|geometry| {
        roughjs_prepare_pinned_stroke(
            RoughGeometryTarget::Svg,
            rims,
            RIM_ROUGHNESS,
            geometry.work_meter,
            geometry.randomness,
        )
        .map(|rim| merman_render_core::rough_svg::ops_to_compact_svg_path_d(&rim))
    });
    let rim_d = rough_rims.as_deref().unwrap_or(rims);
    let _ = write!(
        out,
        r#"<path d="{}" fill="none" stroke="{}" stroke-width="{}" stroke-dasharray="{}" style="fill:none !important;stroke:{} !important;stroke-width:{}px !important"/></g>"#,
        escape_attr(rim_d),
        escape_attr(svg.stroke_color),
        sw,
        escape_attr(svg.geometry.stroke_dasharray),
        escape_attr(svg.stroke_color),
        sw,
    );
}
