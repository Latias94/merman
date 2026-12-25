//! Complete, bounded Mermaid-compatible Requirement SVG emission.

use super::{RequirementEdgeIdentity, RequirementNativeStyle};
use base64::Engine as _;
use merman_model::{OperationPhase, families::requirement::RequirementDiagramModel};
use merman_render_core::rough_svg::RoughRandomness;
#[cfg(all(feature = "rough-svg", feature = "layout-layered"))]
use merman_render_core::rough_svg::paths::roughjs_hand_drawn_stroke_path_for_svg_path;
#[cfg(feature = "rough-svg")]
use merman_render_core::rough_svg::{
    RoughRectSpec, constrained_rough_edge_path, ops_to_svg_path_d as roughjs_ops_to_svg_path_d,
    parse_hex_color_to_srgba as roughjs_parse_hex_color_to_srgba, roughjs_paths_for_rect,
};
#[cfg(all(feature = "rough-svg", feature = "layout-shoal"))]
use merman_render_core::rough_svg::{
    controlled, element_randomness, ops_to_compact_svg_path_d,
    paths::{CompactRoughOutline, compact_rough_outline},
};
use merman_render_core::{
    Bounds, Error, LayoutPoint, Result,
    number_format::canonical_number as fmt,
    resources::OperationWorkMeter,
    root_svg,
    svg_bounds::svg_path_bounds_from_d,
    svg_css::{
        CssSelectorDiagramId, PreparedLookDefs, SvgDiagramIdValue, SvgId, available_local_svg_id,
        escape_css_identifier,
    },
    svg_edge_parity::{
        curve, edge_label_geometry, edge_path, line_hops,
        path_numbers::{fmt_path, json_stringify_points},
        svg_path_length_from_d,
    },
    svg_output::{BoundedSvgOutput, SvgOutput, XmlTextOutput},
    text::{TextMeasurer, TextStyle, svg_label as label},
    theme_svg::viewport::{MeasuredTitle, ViewportSolver},
    xml::{escape_attr, escape_attr_display, escape_xml},
};
#[cfg(feature = "layout-shoal")]
use merman_render_core::{
    LayoutEdge,
    svg_output::cutout,
    theme_svg::edge_label_background::{adaptive_text_ink, literal_fill},
};
#[cfg(feature = "layout-layered")]
use merman_render_core::{
    graph_layout::mermaid_layered::EdgeRouting,
    svg_edge_parity::layered_route::{self, Curve},
};
use merman_theme_contract::v2::{EdgeStyle, MarkerStyle};
#[cfg(all(feature = "layout-shoal", feature = "rough-svg"))]
use roughr::{core::OptionsBuilder, work::WorkError};
use std::fmt::Write as _;
use std::{borrow::Cow, collections::HashSet};

#[cfg(feature = "native-compact")]
mod compact;
mod css;
#[cfg(feature = "native-compact")]
pub use compact::{RequirementCompactRequest, with_native_compact_scene};

/// An owned canonical edge, retained across the root and edge-label passes.
pub struct RequirementCanonicalEdge {
    pub points: Vec<LayoutPoint>,
    pub bounds: Bounds,
}

struct RequirementPaintedEdge {
    d: String,
    #[cfg(all(feature = "layout-shoal", feature = "rough-svg"))]
    rough_centerline: Option<String>,
    label_position: Option<LayoutPoint>,
    canonical: Option<RequirementCanonicalEdge>,
}

#[cfg(all(feature = "layout-shoal", feature = "rough-svg"))]
fn shoal_hand_drawn_box(
    [left, top, right, bottom]: [f64; 4],
    divider_y: Option<f64>,
    work_meter: &OperationWorkMeter,
    randomness: &RoughRandomness,
) -> Result<(CompactRoughOutline, Option<String>)> {
    // Keep a visible pencil wobble on the outline while capping the bow on long sides.
    const OUTLINE_OFFSET: f32 = 3.0;
    let longest_side = (right - left).max(bottom - top);
    let mut options = OptionsBuilder::default()
        .randomness(randomness.clone())
        .roughness(0.7)
        .bowing((200.0 / longest_side.max(200.0)) as f32 * (2.0 / OUTLINE_OFFSET))
        .max_randomness_offset(OUTLINE_OFFSET)
        .preserve_vertices(true)
        .disable_multi_stroke(true)
        .build()
        .expect("valid Requirement hand-drawn options");
    controlled::generate(work_meter, OperationPhase::Emit, |control| {
        let point = roughr::Point2D::new;
        let mut vertices = Vec::with_capacity(6);
        vertices.extend([point(left, top), point(right, top)]);
        let side_anchor = divider_y.filter(|&y| y > top && y < bottom);
        if let Some(y) = side_anchor {
            vertices.push(point(right, y));
        }
        vertices.extend([point(right, bottom), point(left, bottom)]);
        if let Some(y) = side_anchor {
            vertices.push(point(left, y));
        }
        let outline =
            roughr::renderer::linear_path_with_control(&vertices, true, &mut options, control)?;
        // Join the sides into a single closed fill and preserve the divider's two contacts.
        let outline =
            compact_rough_outline(outline, true, control)?.ok_or(WorkError::InvalidGeometry)?;

        // A little jitter gives the divider a pencil stroke without a second bowed line.
        options.bowing = Some(0.0);
        options.max_randomness_offset = Some(0.9);
        let divider = divider_y
            .map(|y| {
                roughr::renderer::line_with_control(left, y, right, y, &mut options, control)
                    .map(|ops| ops_to_compact_svg_path_d(&ops))
            })
            .transpose()?;
        Ok((outline, divider))
    })
}

#[cfg(feature = "layout-shoal")]
pub type RequirementCanonicalEdgePainter<'a> =
    dyn Fn(&LayoutEdge, f64, Option<EdgeStyle>) -> Result<(String, RequirementCanonicalEdge)> + 'a;

#[cfg(feature = "layout-shoal")]
type RequirementCanonicalSketchPainter<'a> = dyn Fn(
        &LayoutEdge,
        f64,
        Option<EdgeStyle>,
        &mut Option<String>,
    ) -> Result<(String, RequirementCanonicalEdge)>
    + 'a;

/// Supplies the composed viewport, ID projection and operation ledger to the balanced writer.
pub struct RequirementSvgContext<'a> {
    diagram_id: SvgId<'a>,
    viewport: root_svg::RootViewportContext<'a>,
    work_meter: &'a OperationWorkMeter,
    #[cfg(feature = "rough-svg")]
    rough_randomness: &'a RoughRandomness,
    #[cfg(feature = "layout-shoal")]
    canonical_routes: Option<&'a RequirementCanonicalEdgePainter<'a>>,
    #[cfg(feature = "layout-shoal")]
    canonical_sketch_routes: Option<&'a RequirementCanonicalSketchPainter<'a>>,
}

impl<'a> RequirementSvgContext<'a> {
    pub fn new(
        diagram_id: SvgId<'a>,
        viewport: root_svg::RootViewportContext<'a>,
        work_meter: &'a OperationWorkMeter,
        rough_randomness: &'a RoughRandomness,
    ) -> Self {
        #[cfg(not(feature = "rough-svg"))]
        let _ = rough_randomness;
        Self {
            diagram_id,
            viewport,
            work_meter,
            #[cfg(feature = "rough-svg")]
            rough_randomness,
            #[cfg(feature = "layout-shoal")]
            canonical_routes: None,
            #[cfg(feature = "layout-shoal")]
            canonical_sketch_routes: None,
        }
    }

    #[cfg(feature = "layout-shoal")]
    pub fn with_canonical_routes(
        mut self,
        painter: &'a RequirementCanonicalEdgePainter<'a>,
    ) -> Self {
        self.canonical_routes = Some(painter);
        self
    }

    #[cfg(feature = "layout-shoal")]
    #[doc(hidden)]
    pub fn with_canonical_sketch_routes(
        mut self,
        painter: &'a RequirementCanonicalSketchPainter<'a>,
    ) -> Self {
        self.canonical_sketch_routes = Some(painter);
        self
    }
}

fn requirement_color_id(border_colors: &[String], color_index: usize) -> Option<String> {
    (!border_colors.is_empty()).then(|| format!("color-{}", color_index % border_colors.len()))
}

fn write_requirement_color_css<I>(
    out: &mut impl SvgOutput,
    diagram_id: I,
    data_look: &str,
    border_colors: &[String],
    background_colors: &[String],
) -> Result<()>
where
    I: SvgDiagramIdValue,
{
    let diagram_id = escape_css_identifier(diagram_id.semantic_value());
    for (index, border_color) in border_colors.iter().enumerate() {
        out.checkpoint()?;
        let background =
            background_colors.get(index.checked_rem(background_colors.len()).unwrap_or(0));
        for shape in ["path", "rect"] {
            let _ = write!(out, "#{diagram_id} [data-look=")
                .and_then(|()| cssparser::serialize_string(data_look, out))
                .and_then(|()| {
                    write!(
                        out,
                        r#"][data-color-id="color-{index}"].node {shape}{{stroke:{border_color};"#,
                    )
                });
            out.checkpoint()?;
            if let Some(background) = background {
                let _ = write!(out, "fill:{background};");
            }
            out.push('}');
            out.checkpoint()?;
        }
    }
    Ok(())
}

#[cfg(test)]
fn requirement_color_css<I: SvgDiagramIdValue>(
    diagram_id: I,
    data_look: &str,
    border_colors: &[String],
    background_colors: &[String],
) -> String {
    let mut css = String::new();
    write_requirement_color_css(
        &mut css,
        diagram_id,
        data_look,
        border_colors,
        background_colors,
    )
    .expect("unbounded test string output");
    css
}

fn write_requirement_stylesheet(
    out: &mut impl SvgOutput,
    diagram_id: impl SvgDiagramIdValue,
    binding: &super::RequirementCssBinding,
    look: &str,
    canonical: bool,
) -> Result<()> {
    binding
        .common
        .write_prefix(out, CssSelectorDiagramId(diagram_id))?;
    write_requirement_color_css(
        out,
        diagram_id,
        look,
        &binding.border_colors,
        &binding.background_colors,
    )?;
    css::write_requirement_css(out, diagram_id, binding, canonical)
}

pub fn render_requirement_diagram_svg_model(
    prepared: &super::RequirementPreparedArtifact,
    model: &RequirementDiagramModel,
    paint_theme: &super::RequirementPaintThemePlan,
    sanitize_config: &merman_model::presentation::PresentationConfig,
    diagram_title: Option<&str>,
    measurer: &dyn TextMeasurer,
    options: &RequirementSvgContext<'_>,
) -> Result<root_svg::RootedSvg> {
    let (layout, prepared_nodes, prepared_edges) = prepared.render_parts();
    let effective_config = sanitize_config;
    let label_measurements =
        prepared.label_measurements_for_render_with_typography(measurer, paint_theme.css());

    fn mermaid_markdown_to_html(
        raw: &str,
        sanitize_config: &merman_model::presentation::PresentationConfig,
    ) -> String {
        let sanitized = super::sanitize_label(raw, sanitize_config.as_config());
        merman_render_core::text::mermaid_markdown_to_xhtml_label_fragment(&sanitized, true)
    }

    #[derive(Debug, Clone, Copy)]
    enum LabelAlignment {
        Center,
        MermaidElkBody,
        Start,
    }

    #[derive(Debug, Clone, Copy)]
    struct LabelForeignObject<'a> {
        html: &'a str,
        width: f64,
        height: f64,
        span_class: &'a str,
        span_style: Option<&'a str>,
        div_class: Option<&'a str>,
        div_style_prefix: Option<&'a str>,
        max_width_px: i64,
        alignment: LabelAlignment,
    }

    fn mk_label_foreign_object(out: &mut impl SvgOutput, spec: LabelForeignObject<'_>) {
        let LabelForeignObject {
            html,
            width,
            height,
            span_class,
            span_style,
            div_class,
            div_style_prefix,
            max_width_px,
            alignment,
        } = spec;
        let (text_align, fallback_anchor) = match alignment {
            LabelAlignment::Center => ("center", ""),
            LabelAlignment::MermaidElkBody => ("left", ""),
            LabelAlignment::Start => ("left", r#" text-anchor="start""#),
        };
        let div_class_attr = div_class
            .map(|c| format!(r#" class="{c}""#))
            .unwrap_or_default();
        let span_style_attr = span_style
            .map(|s| format!(r#" style="{}""#, escape_attr(s)))
            .unwrap_or_default();
        let div_style_prefix = div_style_prefix.unwrap_or("");
        // A table can grow past its requested width to fit an unbreakable word. That
        // min-content expansion retains createText's constrained wrapping mode.
        let constrained_width = max_width_px > 0 && width >= max_width_px as f64;
        let (display, white_space, width_style) = if constrained_width {
            (
                "table",
                "break-spaces",
                format!(" width: {max_width_px}px;"),
            )
        } else {
            ("table-cell", "nowrap", String::new())
        };
        let _ = write!(
            out,
            r#"<foreignObject height="{h}" width="{w}"{fallback_anchor}><div xmlns="http://www.w3.org/1999/xhtml"{div_class_attr} style="{div_style_prefix}display: {display}; white-space: {white_space}; line-height: 1.5; max-width: {max_width}px; text-align: {text_align};{width_style}"><span class="{span_class}"{span_style_attr}>"#,
            w = fmt(width),
            h = fmt(height),
            div_class_attr = div_class_attr,
            span_class = escape_attr_display(span_class),
            span_style_attr = span_style_attr,
            // CSS is an attribute value: Mermaid's text entity decoder would turn
            // numeric colors such as `#051423;` into a Unicode scalar.
            div_style_prefix = escape_attr(div_style_prefix),
            display = display,
            white_space = white_space,
            max_width = max_width_px,
            width_style = width_style,
        );
        out.push_str(html);
        out.push_str("</span></div></foreignObject>");
    }

    fn rough_double_line_path_d(x1: f64, y1: f64, x2: f64, y2: f64) -> String {
        let cx1 = (x1 + x2) / 2.0;
        let cy1 = (y1 + y2) / 2.0;
        let mut out = String::new();
        let _ = write!(
            &mut out,
            "M{x1} {y1} C{cx0} {cy0} {cx1} {cy1} {x2} {y2} M{x1b} {y1b} C{cx0b} {cy0b} {cx1b} {cy1b} {x2b} {y2b}",
            x1 = fmt_path(x1),
            y1 = fmt_path(y1),
            cx0 = fmt_path((x1 * 2.0 + x2) / 3.0),
            cy0 = fmt_path((y1 * 2.0 + y2) / 3.0),
            cx1 = fmt_path((x1 + x2 * 2.0) / 3.0),
            cy1 = fmt_path((y1 + y2 * 2.0) / 3.0),
            x2 = fmt_path(x2),
            y2 = fmt_path(y2),
            x1b = fmt_path(x1),
            y1b = fmt_path(y1),
            cx0b = fmt_path(cx1),
            cy0b = fmt_path(cy1),
            cx1b = fmt_path(cx1 + (x2 - x1) * 0.1),
            cy1b = fmt_path(cy1 + (y2 - y1) * 0.1),
            x2b = fmt_path(x2),
            y2b = fmt_path(y2),
        );
        out
    }

    fn rough_rect_stroke_path_d(x: f64, y: f64, w: f64, h: f64) -> String {
        let x2 = x + w;
        let y2 = y + h;
        let mut out = String::new();
        out.push_str(&rough_double_line_path_d(x, y, x2, y));
        out.push(' ');
        out.push_str(&rough_double_line_path_d(x2, y, x2, y2));
        out.push(' ');
        out.push_str(&rough_double_line_path_d(x2, y2, x, y2));
        out.push(' ');
        out.push_str(&rough_double_line_path_d(x, y2, x, y));
        out
    }

    let diagram_id = options.diagram_id;
    let requirement_config = super::RequirementConfigView::new(effective_config);
    let binding = paint_theme.css();
    let native = binding.native.as_ref();
    let edge_style = binding.edge_style();
    let render_settings = requirement_config.render_settings_with_binding(binding);
    merman_render_core::require_rough_svg(
        "requirement",
        render_settings.look.is_hand_drawn() || edge_style == Some(EdgeStyle::Sketch),
    )?;
    #[cfg(feature = "layout-layered")]
    let layered = prepared.layered.as_ref().and_then(|paint| match paint {
        super::layered::Paint::Axes { routing, routes } => {
            let authored = match edge_style {
                Some(EdgeStyle::Straight | EdgeStyle::Sketch) => "linear",
                Some(EdgeStyle::Orthogonal) => "step",
                _ => "basis",
            };
            // RequirementDB leaves the curve unset. Curved routing preserves that absence,
            // so paint falls back to Flowchart config while line hops inspect the painted path.
            let hint = (*routing != EdgeRouting::Curved || edge_style.is_some())
                .then(|| Curve::for_edge_routing(*routing, authored));
            let curve =
                hint.unwrap_or_else(|| Curve::from_mermaid(requirement_config.flowchart_curve()));
            Some((curve, hint, routes))
        }
        #[cfg(feature = "layout-dagre")]
        super::layered::Paint::DagreFallback => None,
    });
    #[cfg(feature = "layout-layered")]
    let uses_layered = layered.is_some();
    #[cfg(not(feature = "layout-layered"))]
    let uses_layered = false;
    #[cfg(feature = "layout-layered")]
    let layered_label_y_offset =
        uses_layered.then(|| requirement_config.layered_edge_label_y_offset());
    #[cfg(not(feature = "layout-layered"))]
    let layered_label_y_offset: Option<f64> = None;
    #[cfg(feature = "layout-grid")]
    let grid_paint = prepared.grid.as_ref().map(|grid| {
        let mut settings = grid.settings;
        if matches!(
            edge_style,
            Some(EdgeStyle::Orthogonal | EdgeStyle::Straight)
        ) {
            settings.curve = "linear";
        }
        settings
    });
    #[cfg(feature = "layout-grid")]
    let uses_grid = grid_paint.is_some();
    #[cfg(not(feature = "layout-grid"))]
    let uses_grid = false;
    #[cfg(feature = "layout-shoal")]
    let uses_canonical_routes =
        options.canonical_routes.is_some() || options.canonical_sketch_routes.is_some();
    #[cfg(feature = "layout-shoal")]
    let automatic_caption = native
        .filter(|_| uses_canonical_routes)
        .and_then(|native| native.automatic_caption);
    #[cfg(feature = "layout-shoal")]
    let cutout_labels = uses_canonical_routes
        && cutout::is_transparent_paint(&binding.edge_label_background)
        && (!render_settings.edge_html_labels
            || cutout::is_transparent_paint(&binding.requirement_edge_label_background));
    #[cfg(not(feature = "layout-shoal"))]
    let uses_canonical_routes = false;
    let look = render_settings.look;
    let look = look.as_str();
    let layered_hand_drawn =
        uses_layered && look == "handDrawn" && edge_style != Some(EdgeStyle::Sketch);
    let look_attr = format!(r#" data-look="{}""#, escape_attr_display(look));
    let border_colors = &binding.border_colors;
    let has_diagram_id = !diagram_id.semantic_str().is_empty();

    let font_family = Some(render_settings.font_family.clone());
    let font_size = render_settings.font_size;
    #[cfg(feature = "rough-svg")]
    let hand_drawn_seed = options.rough_randomness;
    #[cfg(feature = "rough-svg")]
    let compatibility_sketch_markers = (edge_style == Some(EdgeStyle::Sketch)
        && !uses_canonical_routes)
        .then(|| binding.relation_markers(&requirement_config));
    let html_style_regular = TextStyle {
        font_family: font_family.clone(),
        font_size,
        font_weight: None,
        font_style: None,
    };

    let mut painted_edges = std::collections::HashMap::with_capacity(layout.edges.len());
    #[cfg(feature = "layout-shoal")]
    let mut referenced_markers = [false; 2];
    for (edge_index, edge) in layout.edges.iter().enumerate() {
        #[cfg(not(feature = "layout-layered"))]
        let _ = edge_index;
        let identity = RequirementEdgeIdentity::from(edge);
        let prepared_edge = prepared_edges
            .get(&identity)
            .ok_or_else(|| Error::InvalidModel {
                message: format!(
                    "missing prepared Requirement edge label for {} -> {} ({})",
                    edge.from, edge.to, edge.id
                ),
            })?;
        #[cfg(feature = "layout-shoal")]
        {
            referenced_markers[0] |= prepared_edge.marker_start;
            referenced_markers[1] |= prepared_edge.marker_end;
        }
        #[cfg(feature = "rough-svg")]
        let sketch_path = |d: &str| {
            let (contains, arrow) = compatibility_sketch_markers.unwrap_or_default();
            let markers = (
                if prepared_edge.marker_start {
                    contains
                } else {
                    Default::default()
                },
                if prepared_edge.marker_end {
                    arrow
                } else {
                    Default::default()
                },
            );
            constrained_rough_edge_path(d, markers, options.work_meter, hand_drawn_seed)
        };
        let compatibility_path = || -> Result<String> {
            #[cfg(feature = "layout-layered")]
            if let Some((curve, _, routes)) = layered {
                // Both the painted requirementBox and the measured port rectangle have straight sides.
                // Requirement's markers use the same contact point as the shaft.
                let path = layered_route::path(
                    &routes[edge_index].points,
                    curve,
                    0.0,
                    0.0,
                    options.work_meter,
                )?;
                #[cfg(feature = "rough-svg")]
                if edge_style == Some(EdgeStyle::Sketch) {
                    return sketch_path(&path);
                }
                #[cfg(feature = "rough-svg")]
                if layered_hand_drawn {
                    if let Some(drawn) = roughjs_hand_drawn_stroke_path_for_svg_path(
                        &path,
                        0.3,
                        options.work_meter,
                        hand_drawn_seed,
                    ) {
                        return Ok(drawn);
                    }
                    options.work_meter.checkpoint(OperationPhase::Emit)?;
                }
                return Ok(path);
            }
            #[cfg(feature = "layout-grid")]
            if let Some(settings) = grid_paint
                && edge_style != Some(EdgeStyle::Sketch)
            {
                return crate::grid_edges::shaft(&edge.points, settings, options.work_meter);
            }
            Ok(match edge_style {
                Some(EdgeStyle::Orthogonal) => curve::curve_step_path_d_and_bounds(&edge.points).0,
                Some(EdgeStyle::Straight) => curve::curve_linear_path_d(&edge.points),
                #[cfg(not(feature = "rough-svg"))]
                Some(EdgeStyle::Sketch) => unreachable!("sketch requires rough-svg"),
                #[cfg(feature = "rough-svg")]
                Some(EdgeStyle::Sketch) => {
                    return sketch_path(&curve::curve_linear_path_d(&edge.points));
                }
                Some(EdgeStyle::Curved) => curve::curve_basis_path_d(&edge.points),
                None if prepared.uses_elk() && edge.points.len() <= 2 => {
                    curve::curve_linear_path_d(&edge.points)
                }
                None if prepared.uses_elk() => curve::curve_rounded_path_d(&edge.points, 5.0),
                None => curve::curve_basis_path_d(&edge.points),
            })
        };
        #[cfg(feature = "layout-shoal")]
        let mut rough_centerline = None;
        #[cfg(feature = "layout-shoal")]
        let stroke_outset = binding.canonical_stroke_width(&requirement_config) / 2.0;
        #[cfg(feature = "layout-shoal")]
        let (d, canonical) = if let Some(paint) = options.canonical_sketch_routes {
            let (d, geometry) = paint(edge, stroke_outset, edge_style, &mut rough_centerline)?;
            (d, Some(geometry))
        } else if let Some(paint) = options.canonical_routes {
            let (d, geometry) = paint(edge, stroke_outset, edge_style)?;
            (d, Some(geometry))
        } else {
            (compatibility_path()?, None)
        };
        #[cfg(not(feature = "layout-shoal"))]
        let (d, canonical) = (compatibility_path()?, None);
        let label_position = if prepared_edge.has_label {
            let label = edge.label.as_ref().ok_or_else(|| Error::InvalidModel {
                message: format!(
                    "missing Requirement edge label geometry for {} -> {} ({})",
                    edge.from, edge.to, edge.id
                ),
            })?;
            let anchor = LayoutPoint {
                x: label.x,
                y: label.y,
            };
            Some(if let Some(offset) = layered_label_y_offset {
                LayoutPoint {
                    y: anchor.y + offset,
                    ..anchor
                }
            } else if uses_canonical_routes || uses_grid {
                anchor
            } else {
                edge_label_geometry::position_edge_label(
                    anchor,
                    Some(&edge.points),
                    &edge.points,
                    &d,
                    false,
                )
            })
        } else {
            None
        };
        if painted_edges
            .insert(
                identity,
                RequirementPaintedEdge {
                    d,
                    #[cfg(all(feature = "layout-shoal", feature = "rough-svg"))]
                    rough_centerline,
                    label_position,
                    canonical,
                },
            )
            .is_some()
        {
            return Err(Error::InvalidModel {
                message: format!(
                    "duplicate rendered Requirement edge identity for {} -> {} ({})",
                    edge.from, edge.to, edge.id
                ),
            });
        }
    }

    let hop_paths = if prepared.uses_elk()
        && !matches!(edge_style, Some(EdgeStyle::Curved | EdgeStyle::Sketch))
        && effective_config
            .get_path(&["elk", "lineHops"])
            .and_then(serde_json::Value::as_bool)
            != Some(false)
    {
        options.work_meter.charge(layout.edges.len())?;
        let hop_edges = layout
            .edges
            .iter()
            .filter(|edge| {
                edge_style != Some(EdgeStyle::Orthogonal)
                    || edge
                        .points
                        .windows(2)
                        .all(|pair| pair[0].x == pair[1].x || pair[0].y == pair[1].y)
            })
            .map(|edge| line_hops::LineHopEdge {
                id: edge.id.as_str(),
                points: &edge.points,
                curve: Some(if edge_style.is_some() || edge.points.len() <= 2 {
                    "linear"
                } else {
                    "rounded"
                }),
                arrow_type_start: None,
                arrow_type_end: None,
            })
            .collect::<Vec<_>>();
        line_hops::elk_line_hop_paths(effective_config, &hop_edges, options.work_meter)?
    } else {
        std::collections::HashMap::new()
    };
    #[cfg(feature = "layout-grid")]
    let hop_paths = if let Some(settings) = grid_paint
        && edge_style != Some(EdgeStyle::Sketch)
    {
        crate::line_hops::line_hop_paths(
            crate::line_hops::LineHopPass::Grid {
                edges: &layout.edges,
                settings,
            },
            |_| Ok(crate::line_hops::EdgeHopSpec::default()),
            options.work_meter,
        )?
    } else {
        hop_paths
    };
    #[cfg(feature = "layout-layered")]
    let hop_paths = if let Some((_, hint, _)) = layered
        && edge_style != Some(EdgeStyle::Sketch)
    {
        let style =
            layered_route::line_hop_style(effective_config.get_path(&["layered", "lineHops"]));
        crate::line_hops::line_hop_paths(
            crate::line_hops::LineHopPass::Layered {
                edges: &layout.edges,
                style,
            },
            |edge| {
                let curve = if hint.is_some() {
                    hint
                } else {
                    let d = &painted_edges[&RequirementEdgeIdentity::from(edge)].d;
                    options.work_meter.charge_emit_work(d.len())?;
                    // Both axis and rough writers emit only M/L and these three curve commands.
                    d.contains(['A', 'C', 'Q']).then_some(Curve::Curved)
                };
                Ok(crate::line_hops::EdgeHopSpec {
                    curve: curve.map(Curve::as_str),
                    ..Default::default()
                })
            },
            options.work_meter,
        )?
    } else {
        hop_paths
    };

    // Mermaid derives the root viewport from the rendered SVG subtree. Reconstruct those bounds
    // from final paths and post-path label positions instead of stale Dagre label anchors.
    let bounds_scan_phase = if uses_layered {
        OperationPhase::Emit
    } else {
        OperationPhase::Layout
    };
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for node in &layout.nodes {
        min_x = min_x.min(node.x);
        min_y = min_y.min(node.y);
        max_x = max_x.max(node.x + node.width);
        max_y = max_y.max(node.y + node.height);
    }
    for edge in &layout.edges {
        for point in &edge.points {
            min_x = min_x.min(point.x);
            min_y = min_y.min(point.y);
            max_x = max_x.max(point.x);
            max_y = max_y.max(point.y);
        }
        let identity = RequirementEdgeIdentity::from(edge);
        let painted = &painted_edges[&identity];
        if let Some(canonical) = &painted.canonical {
            min_x = min_x.min(canonical.bounds.min_x);
            min_y = min_y.min(canonical.bounds.min_y);
            max_x = max_x.max(canonical.bounds.max_x);
            max_y = max_y.max(canonical.bounds.max_y);
        } else if let Some(path) = hop_paths
            .get(edge.id.as_str())
            .or_else(|| (uses_grid || uses_layered || native.is_some()).then_some(&painted.d))
        {
            options
                .work_meter
                .charge_work(path.len(), bounds_scan_phase)?;
            if let Some(bounds) = svg_path_bounds_from_d(path) {
                let outset = native.map_or(0.0, |style| style.connector_width / 2.0);
                min_x = min_x.min(bounds.min_x - outset);
                min_y = min_y.min(bounds.min_y - outset);
                max_x = max_x.max(bounds.max_x + outset);
                max_y = max_y.max(bounds.max_y + outset);
            }
        }
        if let (Some(label), Some(position)) = (&edge.label, &painted.label_position) {
            #[cfg(feature = "layout-shoal")]
            let (width, height) = if automatic_caption.is_some() {
                let size = binding.shoal_caption_size(merman_render_core::graph_layout::Size {
                    width: label.width,
                    height: label.height,
                });
                (size.width, size.height)
            } else {
                (label.width, label.height)
            };
            #[cfg(not(feature = "layout-shoal"))]
            let (width, height) = (label.width, label.height);
            min_x = min_x.min(position.x - width / 2.0);
            min_y = min_y.min(position.y - height / 2.0);
            max_x = max_x.max(position.x + width / 2.0);
            max_y = max_y.max(position.y + height / 2.0);
        }
    }
    let mut content_bounds =
        if min_x.is_finite() && min_y.is_finite() && max_x.is_finite() && max_y.is_finite() {
            Bounds {
                min_x,
                min_y,
                max_x,
                max_y,
            }
        } else {
            Bounds {
                min_x: 0.0,
                min_y: 0.0,
                max_x: 0.0,
                max_y: 0.0,
            }
        };
    let diagram_title = diagram_title
        .map(str::trim)
        .filter(|title| !title.is_empty());
    let uses_measured_title = uses_canonical_routes || native.is_some();
    let legacy_title_position = diagram_title.filter(|_| !uses_measured_title).map(|title| {
        let (left, right) = measurer.measure_svg_title_bbox_x(title, &html_style_regular);
        let (ascent, descent) = merman_render_core::text::svg_text_vertical_extents_px(
            measurer,
            title,
            &html_style_regular,
            merman_render_core::text::svg_title_bbox_vertical_extents_px(&html_style_regular),
        );
        let x = (content_bounds.min_x + content_bounds.max_x) / 2.0;
        let y = -render_settings.title_top_margin;
        content_bounds.min_x = content_bounds.min_x.min(x - left);
        content_bounds.max_x = content_bounds.max_x.max(x + right);
        content_bounds.min_y = content_bounds.min_y.min(y - ascent);
        content_bounds.max_y = content_bounds.max_y.max(y + descent);
        (title, x, y)
    });
    let mut out = BoundedSvgOutput::new(options.work_meter);
    let mut aria_labelledby: Option<String> = None;
    let mut aria_describedby: Option<String> = None;
    let mut a11y_nodes = String::new();
    if let Some(t) = model.acc_title.as_deref().filter(|t| !t.is_empty()) {
        aria_labelledby = Some(format!("chart-title-{diagram_id}"));
        let _ = write!(
            &mut a11y_nodes,
            r#"<title id="chart-title-{}">{}</title>"#,
            diagram_id,
            escape_xml(t)
        );
    }
    if let Some(d) = model.acc_descr.as_deref().filter(|d| !d.is_empty()) {
        aria_describedby = Some(format!("chart-desc-{diagram_id}"));
        let _ = write!(
            &mut a11y_nodes,
            r#"<desc id="chart-desc-{}">{}</desc>"#,
            diagram_id,
            escape_xml(d)
        );
    }

    let mut root_chrome = root_svg::RootChrome::new(diagram_id, "requirement");
    root_chrome.class = Some("requirementDiagram");
    root_chrome.aria_labelledby = aria_labelledby.as_deref();
    root_chrome.aria_describedby = aria_describedby.as_deref();
    #[cfg(all(feature = "layout-layered", feature = "layout-dagre"))]
    if matches!(
        &prepared.layered,
        Some(super::layered::Paint::DagreFallback)
    ) {
        root_chrome.extra_attrs = &[("data-layout-fallback", "dagre")];
    }
    root_chrome.dom = root_svg::RootDomProfile {
        fixed_height_placement: root_svg::SvgRootFixedHeightPlacement::AfterXmlns,
        fixed_style_placement: root_svg::RootStylePlacement::Tail,
        ..root_svg::RootDomProfile::default()
    };
    let root_context = &options.viewport;
    let root_document = root_context.begin_document(
        &mut out,
        root_svg::DeferredRootSpec::mermaid(render_settings.use_max_width),
        root_chrome,
    )?;

    out.push_str(&a11y_nodes);

    out.push_str("<style>");
    {
        let mut css_out = XmlTextOutput::new(&mut out);
        write_requirement_stylesheet(
            &mut css_out,
            diagram_id,
            binding,
            look,
            uses_canonical_routes,
        )?;
        if let Some(native) = native {
            let id = escape_css_identifier(diagram_id.semantic_str());
            let _ = write!(
                &mut css_out,
                "#{id} .requirementDiagramTitleText{{font-family:{};font-weight:{};fill:{};}}",
                native.title_family, native.title_weight, native.title_ink,
            );
        }
        css_out.checkpoint()?;
    }
    out.push_str("</style>");
    let look_defs =
        PreparedLookDefs::new(effective_config).with_shadow_flood_color(binding.shadow_flood_color);
    if look_defs.uses_gradient() {
        out.push_str("<defs>");
        look_defs.write_gradient(&mut out, diagram_id)?;
        out.push_str("</defs>");
    }
    out.push_str("<g>");

    // Mermaid 12 selects the Neo variants in requirementRenderer.ts.
    let marker_units = if look == "neo" || uses_canonical_routes || native.is_some() {
        r#" markerUnits="userSpaceOnUse""#
    } else {
        ""
    };
    let marker_stroke = if let Some(native) = native {
        format!(r#" stroke-width="{}""#, fmt(native.connector_width))
    } else if look == "neo" {
        let width = &binding.marker_stroke_width;
        format!(r#" stroke-width="{}""#, escape_attr_display(width))
    } else {
        String::new()
    };
    let arrow_view_box = if look == "neo" {
        r#" viewBox="0 0 25 20""#
    } else {
        ""
    };
    let arrow_join = if look == "neo" {
        r#" stroke-linejoin="miter""#
    } else {
        ""
    };
    #[cfg(feature = "layout-shoal")]
    let written = if uses_canonical_routes && native.is_some() {
        let mut handled = [false; 2];
        for (index, (suffix, spec)) in ["containsStart", "arrowEnd"]
            .into_iter()
            .zip(binding.native_relation_markers())
            .enumerate()
        {
            if !referenced_markers[index] {
                handled[index] = true;
            } else if let Some(spec) = spec {
                out.push_str("<defs>");
                spec.write_definition(
                    &mut out,
                    format_args!("{diagram_id}_requirement-requirement_{suffix}"),
                    &binding.relation_color,
                )?;
                out.push_str("</defs>");
                handled[index] = true;
            }
        }
        handled
    } else {
        [false; 2]
    };
    #[cfg(not(feature = "layout-shoal"))]
    let written = [false; 2];
    if !written[0] {
        let overflow = if native.is_some() {
            r#" overflow="visible""#
        } else {
            ""
        };
        let _ = write!(
            &mut out,
            r#"<defs><marker id="{diagram_id}_requirement-requirement_containsStart" refX="0" refY="10" markerWidth="20" markerHeight="20" orient="auto"{overflow}{marker_units}><g><circle cx="10" cy="10" r="9" fill="none"{marker_stroke}/><line x1="1" x2="19" y1="10" y2="10"{marker_stroke}/><line y1="1" y2="19" x1="10" x2="10"{marker_stroke}/></g></marker></defs>"#,
        );
    }
    if !written[1]
        && let Some((native, path)) =
            native.and_then(|style| style.arrow_path().map(|path| (style, path)))
    {
        let size = fmt(RequirementNativeStyle::ARROW_SIZE);
        let width = fmt(native.connector_width * 10.0 / RequirementNativeStyle::ARROW_SIZE);
        let paint = if native.marker_style == MarkerStyle::Open {
            format!(
                r#" stroke-width="{width}" fill="none" stroke-linecap="round" stroke-linejoin="round""#
            )
        } else {
            r#" stroke="none""#.to_owned()
        };
        let _ = write!(
            &mut out,
            r#"<defs><marker id="{diagram_id}_requirement-requirement_arrowEnd" refX="10" refY="5" markerWidth="{size}" markerHeight="{size}" viewBox="0 0 10 10" orient="auto" overflow="visible"{marker_units}><path d="{path}"{paint}/></marker></defs>"#,
        );
    } else if !written[1] {
        let _ = write!(
            &mut out,
            r#"<defs><marker id="{diagram_id}_requirement-requirement_arrowEnd" refX="20" refY="10" markerWidth="20" markerHeight="20" orient="auto"{marker_units}{marker_stroke}{arrow_view_box}><path d="M0,0&#10;      L20,10&#10;      M20,10&#10;      L0,20"{arrow_join}/></marker></defs>"#,
        );
    }
    options.work_meter.checkpoint(OperationPhase::Emit)?;

    out.push_str(r#"<g class="root">"#);
    out.push_str(r#"<g class="clusters"/>"#);

    out.push_str(if prepared.uses_elk() || uses_grid || uses_layered {
        r#"<g class="edges edgePaths">"#
    } else {
        r#"<g class="edgePaths">"#
    });
    #[cfg(feature = "layout-shoal")]
    let caption_cutouts = if automatic_caption.is_some() || cutout_labels {
        options.work_meter.charge_emit_work(layout.edges.len())?;
        Some(cutout::CaptionCutouts::new(
            layout.edges.iter().filter_map(|edge| {
                let label = edge.label.as_ref()?;
                let position = painted_edges
                    .get(&RequirementEdgeIdentity::from(edge))?
                    .label_position
                    .as_ref()?;
                let bounds = kurbo::Rect::from_center_size(
                    (position.x, position.y),
                    (label.width, label.height),
                );
                Some(automatic_caption.map_or(bounds, |plate| plate.footprint(bounds)))
            }),
            options.work_meter,
        )?)
    } else {
        None
    };
    for (edge_index, e) in layout.edges.iter().enumerate() {
        let identity = RequirementEdgeIdentity::from(e);
        let prepared_label = prepared_edges
            .get(&identity)
            .ok_or_else(|| Error::InvalidModel {
                message: format!(
                    "missing prepared Requirement edge label for {} -> {} ({})",
                    e.from, e.to, e.id
                ),
            })?;
        let rel_type = prepared_label.relationship_type.as_str();
        let is_contains = rel_type == "contains";
        let pattern = if is_contains { "solid" } else { "dashed" };
        let transition = if layered_hand_drawn {
            " transition"
        } else {
            ""
        };
        let class =
            format!("edge-thickness-normal edge-pattern-{pattern}{transition} relationshipLine");
        let style = match (uses_canonical_routes, is_contains) {
            (true, true) => "fill:none;",
            (true, false) => "fill:none;stroke-dasharray:10,7;",
            (false, true) => "fill:none;;;;fill:none;",
            (false, false) => "fill:none;stroke-dasharray: 10,7;;;fill:none;stroke-dasharray: 10,7",
        };

        let painted = painted_edges
            .get(&identity)
            .expect("Requirement edge paths were validated before root rendering");
        let d = painted.d.as_str();
        let mut masked_style = String::new();
        if !uses_canonical_routes
            && look == "neo"
            && let Some(length) = svg_path_length_from_d(d)
        {
            edge_path::write_metered_neo_edge_mask(
                &mut masked_style,
                length,
                [None, None],
                !is_contains,
                false,
                options.work_meter,
            )?;
        }
        masked_style.push_str(style);
        let hopped_d = hop_paths.get(e.id.as_str()).map(String::as_str);
        let style = if let Some(path) = hopped_d {
            line_hops::rewrite_style_after_line_hop(&masked_style, path, options.work_meter)?
        } else {
            std::borrow::Cow::Borrowed(masked_style.as_str())
        };
        let d = hopped_d.unwrap_or(d);
        let data_points = painted
            .canonical
            .as_ref()
            .map_or(e.points.as_slice(), |geometry| geometry.points.as_slice());
        let json = {
            #[cfg(feature = "layout-layered")]
            if let Some((_, _, routes)) = layered {
                super::layered::axis_points_json(e, &routes[edge_index], options.work_meter)?
            } else {
                json_stringify_points(data_points)
            }
            #[cfg(not(feature = "layout-layered"))]
            json_stringify_points(data_points)
        };
        let data_points_b64 = base64::engine::general_purpose::STANDARD.encode(json);

        let mut marker_attr = String::new();
        if prepared_label.marker_start {
            let _ = write!(
                &mut marker_attr,
                r#" marker-start="url(#{diagram_id}_requirement-requirement_containsStart)""#,
            );
        }
        if prepared_label.marker_end {
            let _ = write!(
                &mut marker_attr,
                r#" marker-end="url(#{diagram_id}_requirement-requirement_arrowEnd)""#,
            );
        }

        let dom_id = if uses_canonical_routes {
            format!("{diagram_id}-requirement-edge-{edge_index}")
        } else if has_diagram_id {
            format!("{diagram_id}-{}", prepared_label.rendered_id)
        } else {
            prepared_label.rendered_id.clone()
        };
        options.work_meter.checkpoint(OperationPhase::Emit)?;
        #[cfg(feature = "layout-shoal")]
        let (caption_cutout, separate_caption_markers) = if let (Some(canonical), Some(captions)) =
            (&painted.canonical, &caption_cutouts)
        {
            let bounds = &canonical.bounds;
            let bounds = kurbo::Rect::new(bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y);
            let holes = captions.shaft_holes(
                d,
                bounds,
                binding.canonical_stroke_width(&requirement_config) / 2.0,
                kurbo::Vec2::ZERO,
                options.work_meter,
            )?;
            if holes.is_empty() {
                (None, false)
            } else {
                let id = format!("{diagram_id}_requirement-edge-label-{edge_index}");
                cutout::write_defs(&mut out, &id, bounds, 1.0, &holes, options.work_meter)?;
                let separate = !marker_attr.is_empty() && {
                    let (start, end) = binding.canonical_relation_markers(&requirement_config);
                    [
                        (prepared_label.marker_start, canonical.points.first(), start),
                        (prepared_label.marker_end, canonical.points.last(), end),
                    ]
                    .into_iter()
                    .any(|(visible, point, marker)| {
                        visible
                            && point.is_some_and(|point| {
                                cutout::marker_overlaps(
                                    &holes,
                                    (point.x, point.y).into(),
                                    (marker.trim + marker.depth).max(marker.width / 2.0),
                                )
                            })
                    })
                };
                (Some(id), separate)
            }
        } else {
            (None, false)
        };
        #[cfg(not(feature = "layout-shoal"))]
        let separate_caption_markers = false;

        let _ = write!(
            &mut out,
            r#"<path d="{d}" id="{dom_id}" class="{class}" style="{style}" data-edge="true" data-et="edge" data-id="{id}" data-points="{data_points}"{look_attr}{marker_attr}"#,
            d = escape_attr_display(d),
            dom_id = escape_attr_display(&dom_id),
            id = escape_attr_display(&prepared_label.rendered_id),
            class = escape_attr_display(&class),
            style = escape_attr_display(&style),
            data_points = escape_attr_display(&data_points_b64),
            look_attr = look_attr.as_str(),
            marker_attr = if separate_caption_markers {
                ""
            } else {
                &marker_attr
            },
        );
        #[cfg(all(feature = "layout-shoal", feature = "rough-svg"))]
        if hopped_d.is_none() {
            let _ = write!(
                &mut out,
                "{}",
                merman_render_core::rough_svg::RoughCenterlineAttribute(
                    painted.rough_centerline.as_deref()
                )
            );
        }
        #[cfg(feature = "layout-shoal")]
        if let Some(id) = caption_cutout {
            cutout::write_reference(&mut out, id);
        }
        out.push_str("/>");
        #[cfg(feature = "layout-shoal")]
        if separate_caption_markers {
            cutout::open_marker_carrier(&mut out, d, options.work_meter)?;
            out.push_str(&marker_attr);
            out.push_str("/>");
        }
    }
    out.push_str("</g>");

    out.push_str(r#"<g class="edgeLabels">"#);
    let regular_labels = if uses_grid {
        &[]
    } else {
        layout.edges.as_slice()
    };
    for e in regular_labels {
        let identity = RequirementEdgeIdentity::from(e);
        let prepared_label = prepared_edges
            .get(&identity)
            .ok_or_else(|| Error::InvalidModel {
                message: format!(
                    "missing prepared Requirement edge label for {} -> {} ({})",
                    e.from, e.to, e.id
                ),
            })?;
        let rel_type = prepared_label.relationship_type.as_str();
        debug_assert!(!rel_type.trim().is_empty());
        let label_text = prepared_label.display_text.as_str();
        if prepared_label.has_label {
            label_measurements
                .measure_edge_label_for_render(prepared_label)
                .ok_or_else(|| Error::InvalidModel {
                    message: format!(
                        "missing Requirement edge label measurement for {} -> {} ({})",
                        e.from, e.to, e.id
                    ),
                })?;
        }

        let (w, h) = e
            .label
            .as_ref()
            .map(|label| (label.width, label.height))
            .unwrap_or((0.0, 0.0));
        let svg_text_height = (h - 4.0).max(0.0);
        let svg_text_y = if !render_settings.edge_html_labels && prepared_label.has_label {
            measurer.measure_svg_create_text_bbox_y_offset_px(label_text, &html_style_regular)
        } else {
            0.0
        };
        if prepared_label.has_label {
            let label_position = painted_edges
                .get(&identity)
                .and_then(|painted| painted.label_position.as_ref())
                .expect("Requirement label positions were validated before root rendering");
            let _ = write!(
                &mut out,
                r#"<g class="edgeLabel" transform="translate({x}, {y})">"#,
                x = fmt(label_position.x),
                y = fmt(label_position.y),
            );
            #[cfg(feature = "layout-shoal")]
            if let Some(plate) = automatic_caption {
                let _ = plate.write(&mut out, kurbo::Rect::from_center_size((0.0, 0.0), (w, h)));
            }
            let _ = write!(
                &mut out,
                r#"<g class="label" data-id="{id}" transform="translate({lx}, {ly})">"#,
                id = escape_attr_display(&prepared_label.rendered_id),
                lx = fmt(if render_settings.edge_html_labels {
                    -w / 2.0
                } else {
                    0.0
                }),
                ly = fmt(if render_settings.edge_html_labels {
                    -h / 2.0
                } else {
                    -svg_text_y - svg_text_height / 2.0
                }),
            );
        } else {
            let _ = write!(
                &mut out,
                r#"<g class="edgeLabel"><g class="label" data-id="{id}" transform="translate(0, 0)">"#,
                id = escape_attr_display(&prepared_label.rendered_id),
            );
        }
        if render_settings.edge_html_labels {
            let label_html = mermaid_markdown_to_html(label_text, sanitize_config);
            mk_label_foreign_object(
                &mut out,
                LabelForeignObject {
                    html: &label_html,
                    width: w,
                    height: h,
                    span_class: "edgeLabel",
                    span_style: None,
                    div_class: Some("labelBkg"),
                    div_style_prefix: None,
                    max_width_px: 200,
                    alignment: LabelAlignment::Center,
                },
            );
        } else {
            out.push_str("<g>");
            if prepared_label.has_label {
                let _ = write!(
                    &mut out,
                    r#"<rect class="background" style="" x="{}" y="{}" width="{}" height="{}"/>"#,
                    fmt(-w / 2.0),
                    fmt(svg_text_y - 2.0),
                    fmt(w),
                    fmt(h)
                );
            } else {
                out.push_str(r#"<rect class="background" style="stroke: none"/>"#);
            }
            label::write_svg_text_markdown_wrapped_centered_from_create_text_source(
                &mut out,
                label_text,
                true,
                measurer,
                &html_style_regular,
                Some(200.0),
            );
            out.push_str("</g>");
        }
        out.push_str("</g></g>");
    }
    out.push_str("</g>");

    out.push_str(r#"<g class="nodes">"#);
    let legacy_edge_ids = if uses_canonical_routes {
        HashSet::new()
    } else {
        options.work_meter.charge_emit_work(prepared_edges.len())?;
        prepared_edges
            .values()
            .map(|edge| edge.rendered_id.as_str())
            .collect::<HashSet<_>>()
    };
    for (node_index, n) in layout.nodes.iter().enumerate() {
        let cx = n.x + n.width / 2.0;
        let cy = n.y + n.height / 2.0;
        let prepared_node = prepared_nodes
            .get(&n.id)
            .ok_or_else(|| Error::InvalidModel {
                message: format!("missing prepared Requirement node plan for {}", n.id),
            })?;
        use super::RequirementNodeRenderPlan;
        let (source_ordinal, prepared_node) = match prepared_node {
            RequirementNodeRenderPlan::Semantic {
                source_ordinal,
                label,
            } => (*source_ordinal, label),
            #[cfg(feature = "layout-dagre")]
            RequirementNodeRenderPlan::EdgeLabelAnchor => {
                let _ = write!(
                    &mut out,
                    r#"<g class="label edgeLabel" id="{id}" transform="translate({cx}, {cy})"><rect width="0.1" height="0.1"/><g class="label" style="" transform="translate(0, 0)"><rect/>"#,
                    id = escape_attr_display(&n.id),
                    cx = fmt(cx),
                    cy = fmt(cy),
                );
                if render_settings.html_labels {
                    mk_label_foreign_object(
                        &mut out,
                        LabelForeignObject {
                            html: "",
                            width: 0.0,
                            height: 0.0,
                            span_class: "nodeLabel",
                            span_style: None,
                            div_class: None,
                            div_style_prefix: None,
                            max_width_px: 10,
                            alignment: LabelAlignment::Center,
                        },
                    );
                } else {
                    out.push_str(r#"<g><rect class="background" style="stroke: none"/>"#);
                    label::write_svg_text_markdown_from_create_text_source(&mut out, "", true);
                    out.push_str("</g>");
                }
                out.push_str("</g></g>");
                continue;
            }
        };
        let rendered_node = label_measurements.node_plan_for_render(prepared_node)?;

        let source_requirement = model.requirements.get(source_ordinal);
        let source_classes = source_requirement
            .map(|node| &node.classes)
            .or_else(|| {
                model
                    .elements
                    .get(source_ordinal - model.requirements.len())
                    .map(|node| &node.classes)
            })
            .ok_or_else(|| Error::InvalidModel {
                message: format!("missing Requirement declaration for {}", n.id),
            })?;
        let mut node_classes: Vec<_> = source_classes.iter().map(String::as_str).collect();
        if !node_classes.contains(&"default") {
            node_classes.insert(0, "default");
        }
        let classes_str = format!("node {}", node_classes.join(" "));
        let disambiguated = if !uses_canonical_routes
            && ((has_diagram_id && look_defs.defines_local_id(&n.id, true))
                || legacy_edge_ids.contains(n.id.as_str()))
        {
            Some(available_local_svg_id(
                format!("requirement-node-{node_index}"),
                prepared_nodes.len().saturating_add(legacy_edge_ids.len()),
                |id| prepared_nodes.contains_key(id) || legacy_edge_ids.contains(id),
                options.work_meter,
            )?)
        } else {
            None
        };
        let node_id = disambiguated.as_deref().unwrap_or(&n.id);
        let id_attr = if uses_canonical_routes {
            format!(r#" id="{diagram_id}-requirement-node-{node_index}""#)
        } else if has_diagram_id {
            format!(r#" id="{diagram_id}-{}""#, escape_attr_display(node_id))
        } else {
            format!(r#" id="{}""#, escape_attr_display(node_id))
        };
        options.work_meter.checkpoint(OperationPhase::Emit)?;
        let color_id_attr = requirement_color_id(border_colors, source_ordinal)
            .map(|color_id| format!(r#" data-color-id="{}""#, escape_attr_display(&color_id)))
            .unwrap_or_default();
        let semantic_id_attr = if uses_canonical_routes || disambiguated.is_some() {
            format!(
                r#" data-et="node" data-id="{}""#,
                escape_attr_display(&n.id)
            )
        } else {
            String::new()
        };

        let _ = write!(
            &mut out,
            r#"<g class="{class}"{id_attr}{look_attr}{color_id_attr}{semantic_id_attr} transform="translate({cx}, {cy})">"#,
            class = escape_attr_display(&classes_str),
            id_attr = id_attr,
            look_attr = look_attr.as_str(),
            color_id_attr = color_id_attr,
            cx = fmt(cx),
            cy = fmt(cy),
        );

        let visual =
            paint_theme
                .node_visual(source_ordinal)
                .ok_or_else(|| Error::InvalidModel {
                    message: format!("Requirement final node visual is missing {}", n.id),
                })?;
        let label_styles = &visual.label_styles;
        let label_div_style_prefix = &visual.label_div_style_prefix;
        let svg_text_styles = &visual.svg_text_styles;
        let node_styles = &visual.node_styles;
        let source_text_color = &visual.source_text_color;
        let fill_color = visual.fill.as_str();
        #[cfg(feature = "layout-shoal")]
        let authored_surface =
            (uses_canonical_routes && source_text_color.is_none() && visual.source_fill_is_opaque)
                .then(|| literal_fill(fill_color))
                .flatten();
        let stroke_color = visual.stroke.as_str();
        let stroke_width = visual.stroke_width;
        let fill_style_attr = &visual.fill_style_attr;
        let stroke_style_attr = &visual.stroke_style_attr;

        // RoughJS path geometry does not depend on RGB values. Keep paint-only values such as
        // `transparent` from selecting a different geometry fallback than an opaque color.
        #[cfg(feature = "rough-svg")]
        let geometry_stroke = roughjs_parse_hex_color_to_srgba(stroke_color)
            .unwrap_or_else(|| roughr::Srgba::new(0.0, 0.0, 0.0, 1.0));

        let x = -n.width / 2.0;
        let y = -n.height / 2.0;
        let divider_y = rendered_node.divider_y_offset.map(|offset| y + offset);
        #[cfg(all(feature = "layout-shoal", feature = "rough-svg"))]
        let drawn_box = if uses_canonical_routes && look == "handDrawn" {
            let randomness = element_randomness(
                hand_drawn_seed,
                "requirement.node",
                (source_ordinal as u64).to_le_bytes(),
            );
            let (outline, divider) = shoal_hand_drawn_box(
                [x, y, x + n.width, y + n.height],
                divider_y,
                options.work_meter,
                &randomness,
            )?;
            let bounds = outline.bounds;
            let outset = stroke_width / 2.0 * std::f64::consts::SQRT_2;
            content_bounds.min_x = content_bounds.min_x.min(cx + bounds.min_x - outset);
            content_bounds.min_y = content_bounds.min_y.min(cy + bounds.min_y - outset);
            content_bounds.max_x = content_bounds.max_x.max(cx + bounds.max_x + outset);
            content_bounds.max_y = content_bounds.max_y.max(cy + bounds.max_y + outset);
            Some((outline.d, divider))
        } else {
            None
        };
        let native_box = native.filter(|_| look != "handDrawn");
        let heading = native_box.and_then(|native| {
            if visual.source_owns_fill {
                return None;
            }
            let fill = native.emphasis.as_str();
            let height = rendered_node.divider_y_offset?.clamp(0.0, n.height);
            (height > 0.0).then_some((fill, height))
        });
        if let Some(native) = native_box {
            let outset = visual.native_stroke_outset;
            if outset > 0.0 {
                options.work_meter.charge_emit_work(1)?;
                content_bounds.min_x = content_bounds.min_x.min(n.x - outset);
                content_bounds.min_y = content_bounds.min_y.min(n.y - outset);
                content_bounds.max_x = content_bounds.max_x.max(n.x + n.width + outset);
                content_bounds.max_y = content_bounds.max_y.max(n.y + n.height + outset);
            }
            let radius = native.radius.min(n.width / 2.0).min(n.height / 2.0);
            let (left, top, width, height, rx) =
                (fmt(x), fmt(y), fmt(n.width), fmt(n.height), fmt(radius));
            let _ = write!(
                &mut out,
                r#"<g class="basic label-container outer-path"><rect class="requirement-native-box" x="{left}" y="{top}" width="{width}" height="{height}" rx="{rx}" style="fill:{};stroke:{};stroke-width:{};{}"/>"#,
                escape_attr(fill_color),
                escape_attr(stroke_color),
                fmt(stroke_width),
                escape_attr(node_styles),
            );
            if let Some((fill, heading_height)) = heading {
                let inset = stroke_width / 2.0;
                let (left, right, top) = (x + inset, x + n.width - inset, y + inset);
                let bottom = y + heading_height;
                let r = (radius - inset)
                    .max(0.0)
                    .min((right - left) / 2.0)
                    .min(bottom - top);
                if r >= 0.0 && bottom > top && right > left {
                    let _ = write!(
                        &mut out,
                        r#"<path class="requirement-native-header" d="M{} {} Q{} {} {} {} H{} Q{} {} {} {} V{} H{} Z" style="fill:{};stroke:none"/>"#,
                        fmt(left),
                        fmt(top + r),
                        fmt(left),
                        fmt(top),
                        fmt(left + r),
                        fmt(top),
                        fmt(right - r),
                        fmt(right),
                        fmt(top),
                        fmt(right),
                        fmt(top + r),
                        fmt(bottom),
                        fmt(left),
                        escape_attr(fill),
                    );
                }
            }
            out.push_str("</g>");
        } else {
            let legacy_paths = || {
                let fill_path = format!(
                    "M{} {} L{} {} L{} {} L{} {}",
                    fmt(x),
                    fmt(y),
                    fmt(x + n.width),
                    fmt(y),
                    fmt(x + n.width),
                    fmt(y + n.height),
                    fmt(x),
                    fmt(y + n.height)
                );
                #[cfg(not(feature = "rough-svg"))]
                let stroke_path = rough_rect_stroke_path_d(x, y, n.width, n.height);
                #[cfg(feature = "rough-svg")]
                let stroke_path = roughjs_paths_for_rect(RoughRectSpec {
                    x,
                    y,
                    w: n.width,
                    h: n.height,
                    stroke_width: stroke_width as f32,
                    work_meter: options.work_meter,
                    phase: OperationPhase::Emit,
                    randomness: hand_drawn_seed,
                })
                .map(|(_, stroke_d)| stroke_d)
                .unwrap_or_else(|| rough_rect_stroke_path_d(x, y, n.width, n.height));
                (Cow::from(fill_path), Cow::from(stroke_path))
            };
            #[cfg(all(feature = "layout-shoal", feature = "rough-svg"))]
            let (fill_path, stroke_path) = drawn_box
                .as_ref()
                .map(|(outline, _)| (Cow::from(outline.as_str()), Cow::from(outline.as_str())))
                .unwrap_or_else(legacy_paths);
            #[cfg(not(all(feature = "layout-shoal", feature = "rough-svg")))]
            let (fill_path, stroke_path) = legacy_paths();

            let _ = write!(
                &mut out,
                r#"<g class="basic label-container outer-path" style="{style}">"#,
                style = escape_attr_display(node_styles)
            );
            let _ = write!(
                &mut out,
                r##"<path d="{d}" stroke="none" stroke-width="0" fill="{fill}"{style_attr}/>"##,
                d = escape_attr_display(&fill_path),
                fill = escape_attr_display(fill_color),
                style_attr = fill_style_attr,
            );
            let _ = write!(
                &mut out,
                r##"<path d="{d}" stroke="{stroke}" stroke-width="{stroke_width}" fill="none" stroke-dasharray="0 0"{style_attr}/>"##,
                d = escape_attr_display(&stroke_path),
                stroke = escape_attr_display(stroke_color),
                stroke_width = fmt(stroke_width),
                style_attr = stroke_style_attr,
            );
            out.push_str("</g>");
        }

        // Labels.
        let padding = super::REQUIREMENT_BOX_PADDING;
        for line in &rendered_node.lines {
            let metrics = line.metrics;
            let label_x = if line.keep_centered {
                -metrics.width / 2.0
            } else {
                x + padding / 2.0
            };
            let label_y = y + line.y_offset - metrics.height / 2.0 + padding;
            // Requirement labels can extend above their node after upstream's centering step.
            // Reuse the final render measurement and the coordinates written below; SVG's extra
            // six pixels belong to stacking, while bbox_y retains createText's font-specific top.
            let label_top = cy + label_y + metrics.bbox_y;
            let label_height = if render_settings.html_labels {
                metrics.height
            } else {
                (metrics.height - 6.0).max(0.0)
            };
            content_bounds.min_x = content_bounds.min_x.min(cx + label_x);
            content_bounds.max_x = content_bounds.max_x.max(cx + label_x + metrics.width);
            content_bounds.min_y = content_bounds.min_y.min(label_top);
            content_bounds.max_y = content_bounds.max_y.max(label_top + label_height);
            let row_ink = native
                .filter(|_| source_text_color.is_none())
                .and_then(|native| {
                    if line.keep_centered && heading.is_some() {
                        return Some(native.emphasis_ink.as_str());
                    }
                    if line.source_index == 4 {
                        let req = source_requirement?;
                        if !req.risk.trim().is_empty() {
                            return Some(native.risk_ink(&req.risk));
                        }
                    }
                    None
                });
            #[cfg(feature = "layout-shoal")]
            let adapted_ink = authored_surface.and_then(|surface| {
                adaptive_text_ink(
                    surface,
                    literal_fill(row_ink.unwrap_or(&binding.node_text_color))?,
                )
            });
            #[cfg(not(feature = "layout-shoal"))]
            let adapted_ink: Option<&str> = None;
            let row_ink = adapted_ink.or(row_ink);
            let important = if adapted_ink.is_some() {
                " !important"
            } else {
                ""
            };
            let mut style = if line.bold {
                format!("{label_styles}; font-weight: bold;")
            } else {
                label_styles.to_owned()
            };
            if let Some(ink) = row_ink {
                let _ = write!(&mut style, ";color:{ink}{important};");
            }
            let span_style = if style.trim().is_empty() {
                None
            } else {
                Some(style.as_str())
            };
            let div_style_prefix = {
                let mut p = String::new();
                if !label_div_style_prefix.is_empty() {
                    p.push_str(label_div_style_prefix);
                }
                if line.bold {
                    p.push_str("font-weight: bold; ");
                }
                if let Some(ink) = row_ink {
                    let _ = write!(&mut p, "color:{ink}{important}; ");
                }
                if p.is_empty() { None } else { Some(p) }
            };
            let div_style_prefix = div_style_prefix.as_deref();
            let _ = write!(
                &mut out,
                r#"<g class="label" style="{style}" transform="translate({x}, {y})">"#,
                style = escape_attr_display(&style),
                x = fmt(label_x),
                y = fmt(label_y),
            );
            if render_settings.html_labels {
                let display_html = line
                    .html
                    .as_ref()
                    .ok_or_else(|| Error::InvalidModel {
                        message: format!(
                            "missing prepared Requirement XHTML for {} row {}",
                            n.id, line.source_index
                        ),
                    })?
                    .as_str();
                mk_label_foreign_object(
                    &mut out,
                    LabelForeignObject {
                        html: display_html,
                        width: metrics.width,
                        height: metrics.height,
                        span_class: "nodeLabel markdown-node-label",
                        span_style,
                        div_class: None,
                        div_style_prefix,
                        max_width_px: metrics.max_width_px,
                        alignment: match (line.keep_centered, line.fit_wrap_width_px) {
                            (false, Some(_)) => LabelAlignment::Start,
                            (false, None) if render_settings.body_text_start => {
                                LabelAlignment::MermaidElkBody
                            }
                            _ => LabelAlignment::Center,
                        },
                    },
                );
            } else {
                let source = if line.fit_wrap_width_px.is_some() {
                    Cow::Borrowed(line.display_text.as_str())
                } else {
                    Cow::Owned(super::sanitize_label(
                        &line.display_text,
                        sanitize_config.as_config(),
                    ))
                };
                let mut svg_style = if line.bold {
                    format!("{svg_text_styles}; font-weight: bold;")
                } else {
                    svg_text_styles.to_owned()
                };
                if let Some(ink) = row_ink {
                    let _ = write!(&mut svg_style, ";fill:{ink}{important};");
                }
                let base_style = TextStyle {
                    font_weight: line.measurement_bold.then(|| "bold".to_owned()),
                    ..html_style_regular.clone()
                };
                let text_style = rendered_node.typography.resolve_text_style(&base_style);
                out.push_str(r#"<g><rect class="background" style="stroke: none"/>"#);
                label::write_svg_text_markdown_wrapped_with_first_row_style(
                    &mut out,
                    &source,
                    &svg_style,
                    label::SvgTextFirstRowStyle {
                        style: &style,
                        first_row_start: render_settings.body_text_start && !line.keep_centered,
                    },
                    measurer,
                    &text_style,
                    Some(metrics.max_width_px as f64),
                );
                out.push_str("</g>");
            }
            out.push_str("</g>");
        }

        if let Some(divider_y) = divider_y {
            if let Some(native) = native_box {
                let stroke = if visual.source_owns_stroke {
                    stroke_color
                } else {
                    &native.guide
                };
                let stroke = merman_render_core::theme_svg::contrast::divider_ink(
                    stroke,
                    (visual.source_fill_is_opaque && !visual.source_owns_stroke)
                        .then_some(fill_color),
                );
                let _ = write!(
                    &mut out,
                    r#"<line class="requirement-native-divider" x1="{}" x2="{}" y1="{}" y2="{}" style="stroke:{};stroke-width:{}"/>"#,
                    fmt(x),
                    fmt(x + n.width),
                    fmt(divider_y),
                    fmt(divider_y),
                    escape_attr(stroke.as_ref()),
                    fmt(stroke_width),
                );
            } else if look == "neo" {
                #[cfg(not(feature = "rough-svg"))]
                let (fill_d, stroke_d) = (
                    crate::rect_path(x, divider_y, n.width, 0.001),
                    rough_rect_stroke_path_d(x, divider_y, n.width, 0.001),
                );
                #[cfg(feature = "rough-svg")]
                let (fill_d, stroke_d) = roughjs_paths_for_rect(RoughRectSpec {
                    x,
                    y: divider_y,
                    w: n.width,
                    h: 0.001,
                    stroke_width: stroke_width as f32,
                    work_meter: options.work_meter,
                    phase: merman_model::OperationPhase::Emit,
                    randomness: hand_drawn_seed,
                })
                .unwrap_or_else(|| {
                    (
                        format!(
                            "M{} {} L{} {} L{} {} L{} {}",
                            fmt(x),
                            fmt(divider_y),
                            fmt(x + n.width),
                            fmt(divider_y),
                            fmt(x + n.width),
                            fmt(divider_y + 0.001),
                            fmt(x),
                            fmt(divider_y + 0.001),
                        ),
                        rough_rect_stroke_path_d(x, divider_y, n.width, 0.001),
                    )
                });
                out.push_str(r#"<g class="divider""#);
                if let Some(opacity) = &visual.opacity {
                    let _ = write!(
                        &mut out,
                        r#" style="opacity:{} !important""#,
                        escape_attr_display(opacity)
                    );
                }
                write!(
                    &mut out,
                    r#"><path d="{}" stroke="none" stroke-width="0" fill="{}" fill-rule="evenodd"{fill_style_attr}/><path d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="0 0"{stroke_style_attr}/></g>"#,
                    escape_attr_display(&fill_d), escape_attr_display(fill_color), escape_attr_display(&stroke_d),
                    escape_attr_display(stroke_color), fmt(stroke_width),
                )
                .map_err(|_| Error::InvalidModel {
                    message: "Requirement divider terminal emission failed".to_string(),
                })?;
            } else {
                let legacy_divider = || {
                    #[cfg(not(feature = "rough-svg"))]
                    {
                        rough_double_line_path_d(x, divider_y, x + n.width, divider_y)
                    }
                    #[cfg(feature = "rough-svg")]
                    if let Ok(mut opts) = roughr::core::OptionsBuilder::default()
                        .randomness(hand_drawn_seed.clone())
                        .roughness(0.0)
                        .fill_style(roughr::core::FillStyle::Solid)
                        .stroke(geometry_stroke)
                        .stroke_width(stroke_width as f32)
                        .stroke_line_dash(vec![0.0, 0.0])
                        .stroke_line_dash_offset(0.0)
                        .fill_line_dash(vec![0.0, 0.0])
                        .fill_line_dash_offset(0.0)
                        .disable_multi_stroke(false)
                        .disable_multi_stroke_fill(false)
                        .build()
                    {
                        roughjs_ops_to_svg_path_d(&roughr::renderer::line::<f64>(
                            x,
                            divider_y,
                            x + n.width,
                            divider_y,
                            &mut opts,
                        ))
                    } else {
                        rough_double_line_path_d(x, divider_y, x + n.width, divider_y)
                    }
                };
                #[cfg(all(feature = "layout-shoal", feature = "rough-svg"))]
                let divider_d = drawn_box
                    .and_then(|(_, divider)| divider)
                    .unwrap_or_else(legacy_divider);
                #[cfg(not(all(feature = "layout-shoal", feature = "rough-svg")))]
                let divider_d = legacy_divider();
                write!(
                &mut out,
                r##"<g class="divider" style="{style}"><path d="{d}" stroke="{stroke}" stroke-width="{stroke_width}" fill="none" stroke-dasharray="0 0"{style_attr}/></g>"##,
                style = escape_attr_display(node_styles),
                d = escape_attr_display(&divider_d),
                stroke = escape_attr_display(stroke_color),
                stroke_width = fmt(stroke_width),
                style_attr = stroke_style_attr,
            )
            .map_err(|_| Error::InvalidModel {
                message: "Requirement divider terminal emission failed".to_string(),
            })?;
            }
            out.checkpoint()?;
        }

        out.push_str("</g>");
    }
    #[cfg(feature = "layout-grid")]
    if let Some(grid) = &prepared.grid {
        let prefix = format!("{diagram_id}-");
        for (edge, label) in layout.edges.iter().zip(&grid.labels) {
            options.work_meter.checkpoint(OperationPhase::Emit)?;
            let placement = edge.label.as_ref().ok_or_else(|| Error::InvalidModel {
                message: format!("missing Requirement Grid label geometry for `{}`", edge.id),
            })?;
            options.work_meter.charge_emit_work(edge.id.len())?;
            options.work_meter.charge_emit_work(edge.from.len())?;
            options.work_meter.charge_emit_work(edge.to.len())?;
            let id = available_local_svg_id(
                format!("edge-label-{}-{}-{}", edge.from, edge.to, edge.id),
                layout.nodes.len(),
                |candidate| {
                    let local_id = if has_diagram_id {
                        candidate.strip_prefix(&prefix)
                    } else {
                        Some(candidate)
                    };
                    candidate == diagram_id.semantic_str()
                        || local_id.is_some_and(|id| prepared_nodes.contains_key(id))
                },
                options.work_meter,
            )?;
            label
                .terminal
                .write(&mut out, placement, &id, (0.0, 0.0), false)?;
        }
    }
    out.push_str("</g>");

    out.push_str("</g></g>");

    let viewport_padding = render_settings.viewport_padding;
    if let Some(title) = diagram_title.filter(|_| uses_measured_title) {
        let native_style;
        let title_style = if let Some(native) = native {
            native_style = TextStyle {
                font_family: Some(native.title_family.clone()),
                font_weight: Some(native.title_weight.clone()),
                ..html_style_regular.clone()
            };
            &native_style
        } else {
            &html_style_regular
        };
        let title = MeasuredTitle::prepare(
            title,
            title_style,
            options.viewport.fit_ink_width(viewport_padding),
            measurer,
            options.work_meter,
        )?;
        let mut viewport = ViewportSolver::new(options.work_meter);
        viewport.include(content_bounds.clone(), 0.0)?;
        let at = viewport.place_title(title.extents(), render_settings.title_top_margin)?;
        title.write_text(&mut out, "requirementDiagramTitleText", at, "")?;
        if let Some(bounds) = viewport.into_bounds() {
            content_bounds = bounds;
        }
    } else if let Some((title, title_x, title_y)) = legacy_title_position {
        let _ = write!(
            &mut out,
            r#"<text text-anchor="middle" x="{x}" y="{y}" class="requirementDiagramTitleText""#,
            x = fmt(title_x),
            y = fmt(title_y),
        );
        let _ = write!(&mut out, ">{}</text>", escape_xml(title));
        out.checkpoint()?;
    }

    look_defs.write_shadow_defs(&mut out, diagram_id)?;

    out.push_str("</svg>\n");
    let vb_x = content_bounds.min_x - viewport_padding;
    let vb_y = content_bounds.min_y - viewport_padding;
    let vb_w = ((content_bounds.max_x - content_bounds.min_x) + 2.0 * viewport_padding).max(1.0);
    let vb_h = ((content_bounds.max_y - content_bounds.min_y) + 2.0 * viewport_padding).max(1.0);
    let root_document = root_context.finish_document(
        &mut out,
        root_document,
        root_svg::RootViewportSpec::mermaid(
            root_svg::DiagramBounds::from_view_box(vb_x, vb_y, vb_w, vb_h),
            render_settings.use_max_width,
        )
        .with_max_width(root_svg::RootMaxWidth::Precision {
            value: vb_w,
            significant_digits: 6,
        }),
    )?;
    root_document.complete(out.finish()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_render_core::resources::{RenderResourcePolicy, ResourceLimitId};

    #[cfg(all(feature = "layout-shoal", feature = "rough-svg"))]
    #[test]
    fn shoal_hand_drawn_box_has_a_visible_sketch_and_one_divider_stroke() {
        use kurbo::{BezPath, ParamCurve, Point};
        use roughr::core::{RoughJsSeed, RoughMathRandom};

        let meter = OperationWorkMeter::new(RenderResourcePolicy::constrained());
        let draw = |seed| {
            shoal_hand_drawn_box(
                [-100.0, -80.0, 100.0, 80.0],
                Some(-20.0),
                &meter,
                &RoughRandomness::new(RoughJsSeed::new(seed), RoughMathRandom::new(1)),
            )
            .unwrap()
        };
        let (outline, divider) = draw(73.0);
        assert_ne!(outline.d, draw(74.0).0.d);
        let outline = BezPath::from_svg(&outline.d).unwrap();
        let sides: Vec<_> = outline.segments().collect();
        assert_eq!(sides.len(), 6);
        let max_bow = sides
            .iter()
            .map(|side| {
                let axis = side.end() - side.start();
                axis.cross(side.eval(0.5) - side.start()).abs() / axis.hypot()
            })
            .fold(0.0, f64::max);
        assert!((1.4..=2.2).contains(&max_bow), "outline bow is {max_bow}px");

        let divider = BezPath::from_svg(&divider.unwrap()).unwrap();
        let strokes: Vec<_> = divider.segments().collect();
        assert_eq!(strokes.len(), 1);
        for point in [Point::new(-100.0, -20.0), Point::new(100.0, -20.0)] {
            assert!(sides.iter().any(|side| side.start() == point));
        }
        assert_eq!(strokes[0].start(), Point::new(-100.0, -20.0));
        assert_eq!(strokes[0].end(), Point::new(100.0, -20.0));
    }

    #[test]
    fn requirement_color_css_serializes_the_look_as_a_css_string_inside_xml() {
        let mut svg = String::from("<style>");
        write_requirement_color_css(
            &mut XmlTextOutput::new(&mut svg),
            "requirement",
            "neo\"\\\n&<]]>",
            &["#123456".into()],
            &[],
        )
        .unwrap();
        svg.push_str("</style>");

        let parsed = roxmltree::Document::parse(&svg).unwrap();
        let css = parsed.root_element().text().unwrap();
        assert_eq!(css.matches(r#"[data-look="neo\"\\\a &<]]>"]"#).count(), 2);
    }

    #[test]
    fn palette_css_rejects_repeated_color_expansion_before_retaining_it() {
        let borders = vec!["#123456".to_string(); 4096];
        let backgrounds = vec![format!("rgb({}1 2 3)", " ".repeat(64 * 1024))];
        let policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxSvgBytes, 1024)
            .unwrap();
        let meter = merman_render_core::resources::OperationWorkMeter::new(policy);
        let mut out = BoundedSvgOutput::new(&meter);
        let error = super::write_requirement_color_css(
            &mut XmlTextOutput::new(&mut out),
            "bounded-palette",
            "classic",
            &borders,
            &backgrounds,
        )
        .expect_err("the expanded palette must fail before its first oversized color is retained");
        assert!(out.len() <= 1024);
        let merman_render_core::Error::ResourceLimitExceeded(limit) = error else {
            panic!("expected SVG byte rejection, got {error}");
        };
        assert_eq!(limit.limit, ResourceLimitId::MaxSvgBytes.as_str());
        assert_eq!(limit.max, 1024);
        assert!(limit.actual > limit.max);
    }

    #[test]
    fn requirement_redux_css_preserves_color_slots_and_rule_order() {
        let borders = vec![
            "#e879f9".to_string(),
            "#2dd4bf".to_string(),
            "#fb923c".to_string(),
        ];
        let backgrounds = vec![
            "#fdf4ff".to_string(),
            "#f0fdfa".to_string(),
            "#fff7ed".to_string(),
        ];

        let css = super::requirement_color_css("requirement", "classic", &borders, &backgrounds);
        assert!(css.contains(
            r##"#requirement [data-look="classic"][data-color-id="color-0"].node path{stroke:#e879f9;fill:#fdf4ff;}"##
        ));
        assert!(css.contains(
            r##"#requirement [data-look="classic"][data-color-id="color-1"].node rect{stroke:#2dd4bf;fill:#f0fdfa;}"##
        ));

        let dark_css = super::requirement_color_css("requirement", "classic", &borders, &[]);
        assert!(dark_css.contains(
            r##"#requirement [data-look="classic"][data-color-id="color-0"].node path{stroke:#e879f9;}"##
        ));
        assert!(!dark_css.contains("fill:"), "{dark_css}");

        let config = serde_json::json!({
            "theme": "redux-color",
            "themeVariables": {
                "borderColorArray": borders,
                "bkgColorArray": backgrounds,
                "THEME_COLOR_LIMIT": 3
            }
        });
        let binding = crate::requirement::RequirementCssBinding::resolve(&config, None, None);
        assert_eq!(
            super::requirement_color_id(&binding.border_colors, 5).as_deref(),
            Some("color-2")
        );

        let mut merged = String::new();
        super::write_requirement_stylesheet(
            &mut merged,
            "requirement-colors",
            &binding,
            "classic",
            false,
        )
        .unwrap();
        let colors = merged.find("[data-color-id=").unwrap();
        let family = merged.find("#requirement-colors marker").unwrap();
        let root = merged.find("#requirement-colors :root").unwrap();
        assert!(colors < family && family < root, "{merged}");
    }
}
