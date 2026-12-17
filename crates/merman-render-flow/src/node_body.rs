//! Self-contained Mermaid Flowchart node bodies shared by the Flow SVG producers.

#[cfg(feature = "rough-svg")]
use merman_render_core::rough_svg::{
    ops_to_svg_path_d,
    paths::{
        RoughGeometryTarget, RoughHachure, RoughPathPair, prepare_hachure_svg_path,
        roughjs_prepare_paths_for_svg_path,
    },
    roughjs_circle_operations,
};
use std::{borrow::Cow, time::Duration};

use merman_render_core::rough_svg::RoughRandomness;
use merman_render_core::{
    number_format::canonical_number as fmt,
    resources::OperationWorkMeter,
    svg_output::{SvgOutput, timing::RenderTiming},
    xml::{EscapeAttrDisplay, escape_attr_display},
};

pub(crate) mod basic;
mod datastore;
mod depth;
pub mod document_shapes;
pub(crate) mod label_container;
mod lean_trapezoids;
pub(crate) mod no_label;
mod outer_path;
mod path_layers;
mod rectangle;
mod rectangle_with_divider;
mod rough_paint;
pub(crate) mod shapes;
pub(crate) mod subroutine;

#[cfg(feature = "rough-svg")]
pub(crate) use merman_render_core::rough_svg::closed_path_d_from_points;

#[cfg(not(feature = "rough-svg"))]
pub(crate) fn closed_path_d_from_points(points: &[(f64, f64)]) -> String {
    use std::fmt::Write as _;
    let mut path = String::new();
    for (index, (x, y)) in points.iter().enumerate() {
        let command = if index == 0 { 'M' } else { 'L' };
        let _ = write!(&mut path, "{command}{x},{y} ");
    }
    path.push('Z');
    path
}
pub use crate::cylinders::CylinderBody;
#[cfg(feature = "rough-svg")]
pub use basic::{
    advance_basic_rough_geometry, advance_hexagon_rough_geometry, advance_odd_rough_geometry,
    advance_stadium_rough_geometry,
};
pub use basic::{
    write_circle, write_diamond, write_double_circle, write_hexagon, write_odd, write_stadium,
};
#[cfg(feature = "rough-svg")]
pub use datastore::advance_datastore;
pub use datastore::write_datastore;
#[cfg(feature = "canonical-edge-paint")]
pub(crate) use depth::CanonicalSilhouette;
pub(crate) use depth::native_node_silhouette;
pub use depth::write_native_node_depth;
#[cfg(feature = "rough-svg")]
pub use label_container::advance_hourglass;
pub use label_container::{write_hourglass, write_notched_rectangle};
#[cfg(feature = "rough-svg")]
pub use lean_trapezoids::advance_lean_hand_drawn;
pub use lean_trapezoids::write_lean;
#[cfg(feature = "rough-svg")]
pub use no_label::advance_no_label_rough_geometry;
pub use no_label::{NoLabelStyle, try_write_no_label};
pub use outer_path::{OuterPathBody, OuterPathTranslation};
pub(crate) use path_layers::PathLayerStyles;
pub use rectangle::{RectangleBody, RectangleStyle};
pub use rectangle_with_divider::RectangleWithDivider;
pub use rough_paint::grouped_shape_child_style;
pub(crate) use rough_paint::{RoughBacking, circle_outline, write_hand_drawn_hachure};
pub use shapes::{LayoutNodeBody, MeasuredNodeBody};
#[cfg(feature = "rough-svg")]
pub use subroutine::advance_subroutine;
pub use subroutine::write_subroutine;

/// Layout dimensions and the operation's existing RoughJS inputs.
pub struct NodeBodyGeometry<'a> {
    pub width: f64,
    pub height: f64,
    pub hand_drawn: bool,
    #[cfg(feature = "canonical-edge-paint")]
    #[cfg(feature = "rough-svg")]
    pub(crate) canonical_axis: bool,
    pub stroke_width: f32,
    pub stroke_dasharray: &'a str,
    pub randomness: &'a RoughRandomness,
    pub work_meter: &'a OperationWorkMeter,
}

impl NodeBodyGeometry<'_> {
    #[cfg(not(feature = "rough-svg"))]
    fn circle_path(&self, diameter: f64) -> Option<String> {
        Some(circle_outline(diameter / 2.0))
    }

    #[cfg(feature = "layout-shoal-flat")]
    #[cfg(feature = "rough-svg")]
    fn compact_rough(&self) -> bool {
        self.canonical_axis && self.hand_drawn
    }

    #[cfg(feature = "rough-svg")]
    fn hachure(&self, weight: f32, gap: f32, roughness: f32) -> RoughHachure {
        #[cfg(feature = "layout-shoal-flat")]
        if self.compact_rough() {
            // Keep the texture legible over the solid backing.
            return RoughHachure::backed(weight, gap.max(2.8), roughness);
        }
        RoughHachure::mermaid(weight, gap, roughness)
    }

    #[cfg(feature = "rough-svg")]
    pub(crate) fn write_rough_paths(
        &self,
        paths: merman_render_core::rough_svg::paths::RoughPathPair,
    ) -> Option<(String, String)> {
        #[cfg(feature = "canonical-edge-paint")]
        if self.canonical_axis {
            return paths.into_compact_svg_paths(self.work_meter);
        }
        paths.into_svg_paths(self.work_meter)
    }

    #[cfg(feature = "rough-svg")]
    fn circle_path(&self, diameter: f64) -> Option<String> {
        let circle = roughjs_circle_operations(diameter, self.randomness)?;
        #[cfg(feature = "canonical-edge-paint")]
        if self.canonical_axis {
            return Some(merman_render_core::rough_svg::ops_to_compact_svg_path_d(
                &circle,
            ));
        }
        Some(ops_to_svg_path_d(&circle))
    }

    #[cfg(feature = "rough-svg")]
    fn rough_circle(
        &self,
        target: RoughGeometryTarget,
        diameter: f64,
        stroke_width: f32,
        roughness: f32,
    ) -> Option<RoughPathPair> {
        use merman_render_core::rough_svg::paths::roughjs_prepare_paths_for_circle_with_roughness;

        #[cfg(feature = "layout-shoal-flat")]
        if self.compact_rough() {
            return merman_render_core::rough_svg::paths::prepare_backed_circle(
                target,
                diameter,
                stroke_width,
                self.stroke_dasharray,
                roughness,
                self.work_meter,
                self.randomness,
            );
        }
        roughjs_prepare_paths_for_circle_with_roughness(
            target,
            diameter,
            stroke_width,
            self.stroke_dasharray,
            true,
            roughness,
            self.work_meter,
            self.randomness,
        )
    }
}

/// Resolved body paint and the caller's shape timing counters.
pub struct NodeBodySvg<'a> {
    pub geometry: NodeBodyGeometry<'a>,
    pub style: &'a str,
    pub rough_group_style: &'a str,
    pub(crate) rough_backing: Option<&'a RoughBacking<'a>>,
    pub fill_color: &'a str,
    pub stroke_color: &'a str,
    pub timing: RenderTiming,
    pub rough_time: &'a mut Duration,
    pub rough_calls: &'a mut u32,
}

impl<'a> NodeBodySvg<'a> {
    #[cfg(not(feature = "rough-svg"))]
    fn hand_drawn_path_pair(&mut self, _path: &str) -> Option<(String, String)> {
        None
    }

    #[cfg(not(feature = "rough-svg"))]
    fn solid_path_pair(&mut self, path: &str) -> Option<(String, String)> {
        Some((path.to_owned(), path.to_owned()))
    }

    pub(crate) fn timed_rough<T>(
        &mut self,
        generate: impl FnOnce(&NodeBodyGeometry<'a>) -> T,
    ) -> T {
        if let Some(start) = self.timing.start() {
            *self.rough_calls += 1;
            let result = generate(&self.geometry);
            *self.rough_time += start.elapsed();
            result
        } else {
            generate(&self.geometry)
        }
    }

    #[cfg(feature = "rough-svg")]
    fn hand_drawn_path_pair(&mut self, path: &str) -> Option<(String, String)> {
        if !self.geometry.hand_drawn {
            return None;
        }
        self.timed_rough(|geometry| {
            prepare_node_path(geometry, path, RoughGeometryTarget::Svg)
                .and_then(|paths| geometry.write_rough_paths(paths))
        })
        .filter(|(fill, stroke)| !fill.is_empty() && !stroke.is_empty())
    }

    #[cfg(feature = "rough-svg")]
    fn solid_path_pair(&mut self, path: &str) -> Option<(String, String)> {
        self.timed_rough(|geometry| {
            roughjs_prepare_paths_for_svg_path(
                RoughGeometryTarget::Svg,
                path,
                geometry.stroke_width,
                geometry.stroke_dasharray,
                geometry.work_meter,
                geometry.randomness,
            )
            .and_then(|paths| geometry.write_rough_paths(paths))
        })
    }

    pub(crate) fn mermaid_path_pair(&mut self, path: &str) -> Option<(String, String)> {
        #[cfg(feature = "rough-svg")]
        {
            self.timed_rough(|geometry| {
                merman_render_core::rough_svg::paths::roughjs_paths_for_svg_path(
                    path,
                    geometry.stroke_width,
                    geometry.stroke_dasharray,
                    geometry.work_meter,
                    geometry.randomness,
                )
            })
        }
        #[cfg(not(feature = "rough-svg"))]
        {
            self.solid_path_pair(path)
        }
    }

    pub(crate) fn path_layer_styles(&self) -> PathLayerStyles<'a> {
        PathLayerStyles::new(self.style, self.rough_backing.is_some())
    }

    pub(crate) fn write_solid_path_layers(
        &self,
        out: &mut impl SvgOutput,
        paths: (&str, &str),
        style: &PathLayerStyles<'_>,
        even_odd: bool,
    ) {
        style.write(
            out,
            (paths.0, self.fill_color),
            (paths.1, self.stroke_color),
            (
                f64::from(self.geometry.stroke_width),
                self.geometry.stroke_dasharray,
            ),
            even_odd,
        );
    }

    pub(crate) fn hand_drawn_group_style(&self) -> &'a str {
        if self.rough_backing.is_some() {
            self.style
        } else {
            self.rough_group_style
        }
    }

    fn grouped_child_style(&self) -> Cow<'a, str> {
        if self.rough_backing.is_some() {
            grouped_shape_child_style(self.style)
        } else {
            Cow::Borrowed(self.style)
        }
    }

    pub(crate) fn write_hachure(
        &self,
        out: &mut impl SvgOutput,
        outline: &str,
        hatch: &str,
        width: f64,
    ) {
        write_hand_drawn_hachure(
            out,
            outline,
            hatch,
            width,
            (self.fill_color, self.stroke_color),
            self.rough_backing,
        );
    }

    fn write_hand_drawn_path_pair(
        &self,
        out: &mut impl SvgOutput,
        outline: &str,
        hatch: &str,
        stroke: &str,
        hatch_width: f64,
    ) {
        self.write_hachure(out, outline, hatch, hatch_width);
        let _ = write!(
            out,
            r#"<path d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="{}"/>"#,
            escape_attr(stroke),
            escape_attr(self.stroke_color),
            fmt(f64::from(self.geometry.stroke_width)),
            escape_attr(self.geometry.stroke_dasharray),
        );
    }
}

#[cfg(feature = "rough-svg")]
fn rectangle_backing(body: &NodeBodySvg<'_>, width: f64, height: f64) -> String {
    use kurbo::Shape as _;

    if body.rough_backing.is_some() {
        kurbo::Rect::from_center_size((0.0, 0.0), (width, height))
            .to_path(0.05)
            .to_svg()
    } else {
        String::new()
    }
}

#[cfg(feature = "rough-svg")]
fn circle_backing(body: &NodeBodySvg<'_>, radius: f64) -> String {
    if body.rough_backing.is_some() {
        circle_outline(radius)
    } else {
        String::new()
    }
}

#[cfg(feature = "rough-svg")]
pub(crate) fn prepare_node_path(
    geometry: &NodeBodyGeometry<'_>,
    path: &str,
    target: RoughGeometryTarget,
) -> Option<RoughPathPair> {
    if geometry.hand_drawn {
        #[cfg(feature = "layout-shoal-flat")]
        let hachure = RoughHachure::flowchart_path(geometry.compact_rough());
        #[cfg(not(feature = "layout-shoal-flat"))]
        let hachure = RoughHachure::flowchart_path(false);
        prepare_hachure_svg_path(
            target,
            path,
            geometry.stroke_width,
            geometry.stroke_dasharray,
            hachure,
            geometry.work_meter,
            geometry.randomness,
        )
    } else {
        roughjs_prepare_paths_for_svg_path(
            target,
            path,
            geometry.stroke_width,
            geometry.stroke_dasharray,
            geometry.work_meter,
            geometry.randomness,
        )
    }
}

fn write_raw_filled_stroked_path(out: &mut impl SvgOutput, path: &str, body: &NodeBodySvg<'_>) {
    let _ = write!(
        out,
        r#"<path d="{}" fill="{}" stroke="{}" stroke-width="{}" style="{}"/>"#,
        escape_attr(path),
        escape_attr(body.fill_color),
        escape_attr(body.stroke_color),
        fmt(body.geometry.stroke_width as f64),
        escape_attr(body.style),
    );
}

fn escape_attr(text: &str) -> EscapeAttrDisplay<&str> {
    escape_attr_display(text)
}

pub(crate) struct OptionalStyleAttr<'a>(&'a str);

impl std::fmt::Display for OptionalStyleAttr<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0.trim().is_empty() {
            return Ok(());
        }
        write!(f, r#" style="{}""#, escape_attr_display(self.0))
    }
}
