//! Balanced container shells for Flowchart, Agentflow, and Swimlane.

#[cfg(feature = "rough-svg")]
use std::fmt;
#[cfg(feature = "rough-svg")]
use std::fmt::Write as _;

use kurbo::{Point, Rect, Size, Vec2};
use merman_render_core::rough_svg::RoughRandomness;
#[cfg(feature = "rough-svg")]
use merman_render_core::rough_svg::{
    ops_to_compact_svg_path_d, ops_to_svg_path_d,
    paths::{
        RoughGeometryTarget, RoughPathPair, compact_rough_path_bounds,
        roughjs_prepare_hachure_paths_for_rect, roughjs_prepare_hachure_paths_for_svg_path,
        roughjs_prepare_hand_drawn_stroke_path_for_svg_path,
    },
};
use merman_render_core::{
    Result, number_format::canonical_number as number, resources::OperationWorkMeter,
    svg_output::SvgOutput, xml::escape_attr_display,
};
#[cfg(feature = "rough-svg")]
use merman_render_core::{
    mermaid_style::{ParsedStyleDeclaration, visit_parsed_style_declarations},
    svg_bounds::SvgPathBounds,
};

mod flowchart;
mod geometry;
#[doc(hidden)]
pub mod swimlane;
pub use flowchart::{FlowchartClusterShape, FlowchartClusterSvg, FlowchartClusterTitle};
pub(crate) use geometry::cluster_title_origin;
pub use geometry::{
    PaintedClusterFrame, SwimlaneTerminalGeometry, cluster_container_radius,
    swimlane_terminal_geometry,
};

#[doc(hidden)]
pub fn uses_solved_classic_group_size(
    agentflow: bool,
    native: bool,
    look: merman_render_core::config::DiagramLook<'_>,
) -> bool {
    !agentflow && !native && !look.is_hand_drawn()
}

#[cfg(feature = "rough-svg")]
const ROUGHNESS: f32 = 0.7;
#[cfg(feature = "rough-svg")]
const FILL_WEIGHT: f32 = 3.0;
#[cfg(feature = "rough-svg")]
const HACHURE_GAP: f32 = 1.5;

pub(crate) const ROUGH_CLUSTER_CLASS: &str = "merman-rough-cluster";
pub(crate) const ROUGH_CONTAINER_OUTLINE_CLASS: &str = "merman-rough-container-outline";
pub(crate) const ROUGH_CONTAINER_HACHURE_CLASS: &str = "merman-rough-container-hachure";

/// Resolved colors and admitted source declarations for a container shell.
#[derive(Clone, Copy)]
pub struct ClusterShellPaint<'a> {
    pub style: &'a str,
    pub fill: &'a str,
    pub stroke: &'a str,
}

/// The facade selects the form using the resolved theme, family, and route contract.
pub enum ClusterShellForm<'a> {
    Native {
        radius: f64,
        stroke_width: f64,
    },
    Agentflow {
        stroke: &'a str,
        canonical_fill: Option<(&'a str, f64)>,
    },
    Flowchart {
        inline_fill: bool,
    },
}

/// Authored stroke declarations and the operation's shared Rough state.
#[derive(Clone, Copy)]
pub struct ClusterHandDrawn<'a> {
    pub stroke_width: Option<&'a str>,
    pub stroke_dasharray: Option<&'a str>,
    pub solid_backing: bool,
    #[cfg(feature = "rough-svg")]
    paletted: bool,
    pub work_meter: &'a OperationWorkMeter,
    pub randomness: &'a RoughRandomness,
}

impl ClusterHandDrawn<'_> {
    #[cfg(feature = "rough-svg")]
    fn stroke_width(&self) -> f32 {
        Self::resolve_stroke_width(self.stroke_width)
    }

    #[cfg(any(feature = "rough-svg", feature = "layout-shoal-flat"))]
    fn resolve_stroke_width(stroke_width: Option<&str>) -> f32 {
        stroke_width
            .and_then(|raw| raw.trim_end_matches("px").trim().parse::<f32>().ok())
            .unwrap_or(1.3)
    }

    #[cfg(feature = "rough-svg")]
    fn dash(&self) -> &str {
        self.stroke_dasharray.unwrap_or("0 0")
    }

    #[cfg(feature = "rough-svg")]
    fn write_palette_class(&self, out: &mut impl SvgOutput, role: &str) {
        if self.paletted {
            let _ = write!(out, r#" class="{role}""#);
        }
    }

    #[cfg(feature = "rough-svg")]
    fn outline_path(&self, path: &str) -> Result<Option<SketchedShell>> {
        let Some(ops) = roughjs_prepare_hand_drawn_stroke_path_for_svg_path(
            RoughGeometryTarget::Svg,
            path,
            ROUGHNESS,
            self.work_meter,
            self.randomness,
        ) else {
            return Ok(None);
        };
        let (d, bounds) = if self.solid_backing {
            self.work_meter.charge_emit_work(ops.ops.len())?;
            let Some(bounds) = compact_rough_path_bounds(&ops) else {
                return Ok(None);
            };
            (ops_to_compact_svg_path_d(&ops), Some(bounds))
        } else {
            (ops_to_svg_path_d(&ops), None)
        };
        Ok(Some(SketchedShell {
            hatch: String::new(),
            d,
            bounds,
        }))
    }

    #[cfg(feature = "rough-svg")]
    fn shell_paths(&self, paths: Option<RoughPathPair>) -> Result<Option<SketchedShell>> {
        let Some(paths) = paths else { return Ok(None) };
        if self.solid_backing {
            Ok(paths
                .into_compact_outline(self.work_meter)?
                .map(|outline| SketchedShell {
                    hatch: String::new(),
                    d: outline.d,
                    bounds: Some(outline.bounds),
                }))
        } else {
            Ok(paths.into_svg_paths(self.work_meter).map(|(hatch, d)| {
                let bounds = merman_render_core::svg_bounds::svg_path_bounds_from_d(&d);
                SketchedShell { hatch, d, bounds }
            }))
        }
    }

    #[cfg(feature = "rough-svg")]
    /// Advance the ordinary container's Rough state for a geometry-only query.
    /// The caller owns eligibility, frame resolution, and its surrounding Layout checkpoints.
    pub fn advance_cluster(&self, frame: PaintedClusterFrame, agentflow: bool) {
        let PaintedClusterFrame { origin, size } = frame;
        if agentflow {
            let path = rounded_rect_path_d(origin, size, 10.0);
            let _ = roughjs_prepare_hand_drawn_stroke_path_for_svg_path(
                RoughGeometryTarget::Query,
                &path,
                ROUGHNESS,
                self.work_meter,
                self.randomness,
            );
        } else {
            let path = rounded_rect_path_d(origin, size, 0.0);
            let _ = roughjs_prepare_hachure_paths_for_svg_path(
                RoughGeometryTarget::Query,
                &path,
                self.stroke_width(),
                self.dash().trim(),
                FILL_WEIGHT,
                HACHURE_GAP,
                ROUGHNESS,
                self.work_meter,
                self.randomness,
            );
        }
    }
}

#[cfg(feature = "rough-svg")]
struct SketchedShell {
    hatch: String,
    d: String,
    bounds: Option<SvgPathBounds>,
}

#[cfg(feature = "rough-svg")]
fn stroked_bounds(bounds: SvgPathBounds, stroke_width: f64) -> Rect {
    let outset = stroke_width / 2.0;
    Rect::new(bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y).inflate(outset, outset)
}

/// Write the complete painted child of a Flowchart or Agentflow cluster.
/// The caller owns the outer group, title, and end-of-layer checkpoint.
fn write_cluster_shell(
    out: &mut impl SvgOutput,
    frame: PaintedClusterFrame,
    paint: ClusterShellPaint<'_>,
    form: ClusterShellForm<'_>,
    rough: Option<ClusterHandDrawn<'_>>,
) -> Result<Option<Rect>> {
    let PaintedClusterFrame { origin, size } = frame;
    match form {
        ClusterShellForm::Native {
            radius,
            stroke_width,
        } => {
            #[cfg(feature = "rough-svg")]
            let outline = rough
                .map(|rough| rough.outline_path(&rounded_rect_path_d(origin, size, radius)))
                .transpose()?
                .flatten();
            let _ = write!(
                out,
                r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{}" style="fill:{};stroke:{};stroke-width:{}px"#,
                number(origin.x),
                number(origin.y),
                number(size.width),
                number(size.height),
                number(radius),
                escape_attr_display(paint.fill),
                escape_attr_display(paint.stroke),
                number(stroke_width),
            );
            if !paint.style.is_empty() {
                let _ = write!(out, ";{}", escape_attr_display(paint.style));
            }
            #[cfg(feature = "rough-svg")]
            if outline.is_some() {
                // Keep the fill frame used by clipping and contrast sampling.
                out.push_str(";stroke:none !important");
            }
            out.push_str(r#""/>"#);
            #[cfg(feature = "rough-svg")]
            if let Some(SketchedShell { d, bounds, .. }) = outline {
                let border_style = rough_style_from_node_style(paint.style, |declaration| {
                    let property = declaration.property();
                    (property.starts_with("stroke") || property == "opacity")
                        .then(|| declaration.property_css())
                });
                let _ = write!(
                    out,
                    r#"<path class="{ROUGH_CONTAINER_OUTLINE_CLASS}" d="{}" fill="none" stroke="{}" stroke-width="{}"{}/>"#,
                    escape_attr_display(&d),
                    escape_attr_display(paint.stroke),
                    number(stroke_width),
                    rough_style_attr(&border_style),
                );
                let width =
                    rough
                        .and_then(|rough| rough.stroke_width)
                        .map_or(stroke_width, |width| {
                            width
                                .trim_end_matches("px")
                                .trim()
                                .parse()
                                .unwrap_or(stroke_width)
                        });
                return Ok(bounds.map(|bounds| stroked_bounds(bounds, width)));
            }
            Ok(None)
        }
        ClusterShellForm::Agentflow {
            stroke,
            canonical_fill,
        } => write_agentflow_shell(out, origin, size, paint, stroke, canonical_fill, rough),
        ClusterShellForm::Flowchart { inline_fill } => {
            write_flowchart_shell(out, origin, size, paint, inline_fill, rough)
        }
    }
}

fn write_agentflow_shell(
    out: &mut impl SvgOutput,
    origin: Point,
    size: Size,
    #[cfg_attr(not(feature = "rough-svg"), allow(unused_variables))] paint: ClusterShellPaint<'_>,
    stroke: &str,
    canonical_fill: Option<(&str, f64)>,
    #[cfg_attr(not(feature = "rough-svg"), allow(unused_variables))] rough: Option<
        ClusterHandDrawn<'_>,
    >,
) -> Result<Option<Rect>> {
    #[cfg(feature = "rough-svg")]
    if let Some(rough) = rough {
        let path = rounded_rect_path_d(origin, size, 10.0);
        if let Some(SketchedShell { d, bounds, .. }) = rough.outline_path(&path)? {
            out.push_str("<g>");
            if rough.solid_backing {
                let _ = write!(
                    out,
                    r#"<rect class="merman-rough-backing" x="{}" y="{}" width="{}" height="{}" rx="10" style=""#,
                    number(origin.x),
                    number(origin.y),
                    number(size.width),
                    number(size.height),
                );
                if let Some((fill, opacity)) = canonical_fill {
                    let _ = write!(
                        out,
                        "fill:{};fill-opacity:{};",
                        escape_attr_display(fill),
                        number(opacity)
                    );
                } else {
                    let _ = write!(out, "fill:{};", escape_attr_display(paint.fill));
                }
                write_backing_style(out, paint.style);
            }
            let _ = write!(
                out,
                r#"<path d="{}" stroke="{}" stroke-width="0.75" fill="none" stroke-dasharray="{}"/></g>"#,
                escape_attr_display(&d),
                escape_attr_display(stroke),
                escape_attr_display(rough.dash()),
            );
            return Ok(bounds.map(|bounds| stroked_bounds(bounds, 0.75)));
        }
    }
    let _ = write!(
        out,
        r#"<rect rx="10" ry="10" x="{}" y="{}" width="{}" height="{}" fill="none" stroke="{}" stroke-width="0.75px""#,
        number(origin.x),
        number(origin.y),
        number(size.width),
        number(size.height),
        escape_attr_display(stroke),
    );
    if let Some((fill, opacity)) = canonical_fill {
        let _ = write!(
            out,
            r#" style="fill:{};fill-opacity:{}""#,
            escape_attr_display(fill),
            number(opacity),
        );
    }
    out.push_str("/>");
    Ok(None)
}

fn write_flowchart_shell(
    out: &mut impl SvgOutput,
    origin: Point,
    size: Size,
    paint: ClusterShellPaint<'_>,
    inline_fill: bool,
    #[cfg_attr(not(feature = "rough-svg"), allow(unused_variables))] rough: Option<
        ClusterHandDrawn<'_>,
    >,
) -> Result<Option<Rect>> {
    #[cfg(feature = "rough-svg")]
    if let Some(rough) = rough {
        let stroke_width = rough.stroke_width();
        let stroke_dasharray = rough.dash().trim();
        let path = rounded_rect_path_d(origin, size, 0.0);
        let paths = roughjs_prepare_hachure_paths_for_svg_path(
            RoughGeometryTarget::Svg,
            &path,
            stroke_width,
            stroke_dasharray,
            FILL_WEIGHT,
            HACHURE_GAP,
            ROUGHNESS,
            rough.work_meter,
            rough.randomness,
        );
        if let Some(SketchedShell { hatch, d, bounds }) = rough.shell_paths(paths)? {
            out.push_str("<g");
            rough.write_palette_class(out, ROUGH_CLUSTER_CLASS);
            out.push('>');
            if rough.solid_backing {
                // The fill is the surface used by the contrast pass before emission.
                let _ = write!(
                    out,
                    r#"<rect class="merman-rough-backing" x="{}" y="{}" width="{}" height="{}" style="fill:{};"#,
                    number(origin.x),
                    number(origin.y),
                    number(size.width),
                    number(size.height),
                    escape_attr_display(paint.fill),
                );
                write_backing_style(out, paint.style);
            } else {
                let background_style = rough_background_style(paint.style);
                let _ = write!(
                    out,
                    r#"<path d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="0 0"{} />"#,
                    escape_attr_display(&hatch),
                    escape_attr_display(paint.fill),
                    number(FILL_WEIGHT as f64),
                    rough_style_attr(&background_style),
                );
            }
            let border_style = rough_border_style(paint.style);
            let _ = write!(
                out,
                r#"<path d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="{}"{} /></g>"#,
                escape_attr_display(&d),
                escape_attr_display(paint.stroke),
                number(stroke_width as f64),
                escape_attr_display(stroke_dasharray),
                rough_style_attr(&border_style),
            );
            return Ok(bounds.map(|bounds| stroked_bounds(bounds, f64::from(stroke_width))));
        }
    }

    out.push_str(r#"<rect style=""#);
    if inline_fill {
        // Inline fill keeps browser palette selectors and raster exports in agreement.
        let _ = write!(out, "fill:{};", escape_attr_display(paint.fill));
    }
    let _ = write!(
        out,
        r#"{}" x="{}" y="{}" width="{}" height="{}"/>"#,
        escape_attr_display(paint.style),
        number(origin.x),
        number(origin.y),
        number(size.width),
        number(size.height),
    );
    Ok(None)
}

/// Paint the body and title strip in that order inside the caller's Swimlane group.
fn write_swimlane_shell(
    out: &mut impl SvgOutput,
    [body, title]: [Rect; 2],
    translation: Vec2,
    group_origin: Point,
    is_pool: bool,
    paint: ClusterShellPaint<'_>,
    rough: Option<ClusterHandDrawn<'_>>,
) -> Result<Option<Rect>> {
    let (body_class, title_class) = if is_pool {
        ("pool-body swimlane-body", "pool-title swimlane-title")
    } else {
        ("swimlane-body", "swimlane-title")
    };
    let mut bounds = None;
    for (rect, class_name, filled) in [(body, body_class, false), (title, title_class, true)] {
        let origin = Point::new(
            rect.x0 + translation.x - group_origin.x,
            rect.y0 + translation.y - group_origin.y,
        );
        let size = Size::new(rect.width().max(0.0), rect.height().max(0.0));
        if let Some(ink) = write_swimlane_rect(out, origin, size, class_name, paint, filled, rough)?
        {
            bounds = Some(bounds.map_or(ink, |prior: Rect| prior.union(ink)));
        }
    }
    Ok(bounds)
}

fn write_swimlane_rect(
    out: &mut impl SvgOutput,
    origin: Point,
    size: Size,
    class_name: &str,
    paint: ClusterShellPaint<'_>,
    filled: bool,
    #[cfg_attr(not(feature = "rough-svg"), allow(unused_variables))] rough: Option<
        ClusterHandDrawn<'_>,
    >,
) -> Result<Option<Rect>> {
    let fill = filled.then_some(paint.fill);
    #[cfg(feature = "rough-svg")]
    if let Some(rough) = rough {
        let stroke_width = rough.stroke_width();
        let stroke_dasharray = rough.dash().trim();
        // RoughJS creates the outline before the fill. The unfilled body still generates both
        // paths to preserve the seeded outline and the next shape's Rough state.
        let paths = roughjs_prepare_hachure_paths_for_rect(
            RoughGeometryTarget::Svg,
            origin.x,
            origin.y,
            size.width,
            size.height,
            stroke_width,
            stroke_dasharray,
            FILL_WEIGHT,
            HACHURE_GAP,
            ROUGHNESS,
            rough.work_meter,
            rough.randomness,
        );
        if let Some(SketchedShell { hatch, d, bounds }) = rough.shell_paths(paths)? {
            let _ = write!(out, r#"<g class="{}">"#, escape_attr_display(class_name));
            if rough.solid_backing {
                let _ = write!(
                    out,
                    r#"<rect class="{} merman-rough-backing" x="{}" y="{}" width="{}" height="{}" fill="{}" style=""#,
                    escape_attr_display(class_name),
                    number(origin.x),
                    number(origin.y),
                    number(size.width),
                    number(size.height),
                    escape_attr_display(fill.unwrap_or("none")),
                );
                write_backing_style(out, paint.style);
            } else if let Some(fill) = fill {
                let background_style = rough_background_style(paint.style);
                out.push_str("<path");
                rough.write_palette_class(out, ROUGH_CONTAINER_HACHURE_CLASS);
                let _ = write!(
                    out,
                    r#" d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="0 0"{} />"#,
                    escape_attr_display(&hatch),
                    escape_attr_display(fill),
                    number(FILL_WEIGHT as f64),
                    rough_style_attr(&background_style),
                );
            }
            let border_style = rough_border_style(paint.style);
            out.push_str("<path");
            rough.write_palette_class(out, ROUGH_CONTAINER_OUTLINE_CLASS);
            let _ = write!(
                out,
                r#" d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="{}"{} /></g>"#,
                escape_attr_display(&d),
                escape_attr_display(paint.stroke),
                number(stroke_width as f64),
                escape_attr_display(stroke_dasharray),
                rough_style_attr(&border_style),
            );
            return Ok(bounds.map(|bounds| stroked_bounds(bounds, f64::from(stroke_width))));
        }
    }

    let _ = write!(
        out,
        r#"<rect class="{}" style="{}" x="{}" y="{}" width="{}" height="{}" fill="{}" stroke="{}"/>"#,
        escape_attr_display(class_name),
        escape_attr_display(paint.style),
        number(origin.x),
        number(origin.y),
        number(size.width),
        number(size.height),
        escape_attr_display(fill.unwrap_or("none")),
        escape_attr_display(paint.stroke),
    );
    Ok(None)
}

#[cfg(feature = "rough-svg")]
fn write_backing_style(out: &mut impl SvgOutput, style: &str) {
    let style = style.trim_matches(|ch: char| ch == ';' || ch.is_ascii_whitespace());
    if !style.is_empty() {
        let _ = write!(out, "{};", escape_attr_display(style));
    }
    out.push_str(r#"stroke:none !important"/>"#);
}

#[cfg(feature = "rough-svg")]
fn rounded_rect_path_d(
    Point { x, y }: Point,
    Size {
        width: w,
        height: h,
    }: Size,
    r: f64,
) -> String {
    let mut out = String::new();
    let _ = write!(
        &mut out,
        "M {} {} H {} A {} {} 0 0 1 {} {} V {} A {} {} 0 0 1 {} {} H {} A {} {} 0 0 1 {} {} V {} A {} {} 0 0 1 {} {} Z",
        number(x + r),
        number(y),
        number(x + w - r),
        number(r),
        number(r),
        number(x + w),
        number(y + r),
        number(y + h - r),
        number(r),
        number(r),
        number(x + w - r),
        number(y + h),
        number(x + r),
        number(r),
        number(r),
        number(x),
        number(y + h - r),
        number(y + r),
        number(r),
        number(r),
        number(x + r),
        number(y),
    );
    out
}

#[cfg(feature = "rough-svg")]
fn rough_background_style(style: &str) -> String {
    rough_style_from_node_style(style, |declaration| {
        (declaration.property() == "fill").then_some("stroke")
    })
}

#[cfg(feature = "rough-svg")]
fn rough_border_style(style: &str) -> String {
    rough_style_from_node_style(style, |declaration| {
        declaration
            .property()
            .starts_with("stroke")
            .then(|| declaration.property_css())
    })
}

#[cfg(feature = "rough-svg")]
fn rough_style_from_node_style<'a>(
    style: &'a str,
    mut property: impl FnMut(&ParsedStyleDeclaration<'a>) -> Option<&'a str>,
) -> String {
    let mut out = String::new();
    visit_parsed_style_declarations(style, |declaration| {
        let Some(property) = property(&declaration) else {
            return;
        };
        if !out.is_empty() {
            out.push(';');
        }
        out.push_str(property);
        out.push(':');
        out.push_str(declaration.source_value());
    });
    out
}

#[cfg(feature = "rough-svg")]
fn rough_style_attr(style: &str) -> impl fmt::Display + '_ {
    fmt::from_fn(move |f| {
        let style = style.trim();
        if style.is_empty() {
            return Ok(());
        }
        write!(f, r#" style="{}""#, escape_attr_display(style))
    })
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "rough-svg")]
    use super::rough_background_style;

    #[cfg(feature = "rough-svg")]
    #[test]
    fn rough_title_style_rewrites_only_the_property_and_keeps_quoted_css_intact() {
        let style = r#"fill:"R&amp;D;fill" !important;stroke:#123456"#;
        assert_eq!(
            rough_background_style(style),
            r#"stroke:"R&amp;D;fill" !important"#
        );
    }
}
