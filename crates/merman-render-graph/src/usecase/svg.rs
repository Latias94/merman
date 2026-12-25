//! Mermaid 12 Usecase paint over its prepared graph and measured labels.

#[cfg(feature = "layout-shoal")]
use super::theme::UsecaseCssPaint;
use super::{
    UsecaseCssBinding, UsecaseEdgePlan, UsecaseLabelPlan, UsecaseNodePlan, UsecasePrepared,
    accessible_html_text, create_text_source,
    marker::{RELATIONSHIP_DASH, ThemedArrow},
    package_tab_geometry, sanitize_source_label, shoal_html_labels, usecase_diagram_padding,
};
use base64::Engine as _;
#[cfg(any(feature = "rough-svg", feature = "layout-shoal"))]
use kurbo::Vec2;
use kurbo::{BezPath, Ellipse, ParamCurve, PathSeg, Rect, Shape};
use merman_model::families::usecase::{
    UsecaseActorType, UsecaseAnimation, UsecaseDiagramModel, UsecaseLabelType, UsecaseNodeKind,
    UsecaseRelationshipType,
};
use merman_model::runtime::OperationContext;
#[cfg(feature = "layout-shoal")]
use merman_render_core::theme_svg::edge_label_background::{
    TransparentCanvasCaption, adaptive_text_ink,
};
use merman_render_core::{
    Bounds, Error, LayoutLabel, LayoutNode, Result,
    config::{config_f64, config_string, json_bool, value_at},
    html::html_label_overflow_attr,
    icon_registry::IconRegistry,
    mermaid_style::{
        CssCascadedValue, CssDeclarationWinner, is_safe_browser_css_color_value,
        parse_authored_style,
    },
    number_format::canonical_number as fmt,
    resources::OperationWorkMeter,
    root_svg::{self, RootViewportContext},
    rough_svg::operation_randomness,
    svg_css::SvgId,
    svg_edge_parity::{
        edge_path, line_hops, markers::BaseEdgeMarkerKind, path_numbers::json_stringify_points,
    },
    svg_output::{BoundedSvgOutput, SvgOutput, cutout},
    text::{self, TextMeasurer, svg_label as label},
    theme_svg::{
        elevation,
        viewport::{MeasuredTitle, TitleExtents, ViewportSolver},
    },
    xml::{escape_attr, escape_xml},
};
#[cfg(feature = "layout-shoal")]
use merman_theme_contract::v2::{Color, EdgeLabelBackground, Paint};
use merman_theme_contract::v2::{FamilyTheme, MarkerStyle};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

#[cfg(feature = "layout-shoal")]
mod canonical;
#[cfg(feature = "layout-shoal")]
pub use canonical::UsecasePaintedEdge;
#[cfg(feature = "native-compact")]
mod compact;
#[cfg(feature = "layout-grid")]
mod grid;
#[cfg(feature = "layout-layered")]
mod layered;
#[cfg(feature = "layout-shoal")]
mod paint;
mod shapes;
#[cfg(feature = "native-compact")]
pub use compact::{UsecaseCompactRequest, with_native_compact_scene};
#[cfg(feature = "rough-svg")]
use merman_render_core::rough_svg::constrained_rough_edge_path;
#[cfg(feature = "rough-svg")]
mod sketch;
#[cfg(all(test, feature = "layout-shoal"))]
mod tests;
mod theme;

#[cfg(feature = "layout-shoal")]
pub type UsecaseEdgePainter<'a> =
    dyn Fn(&mut Bounds) -> Result<Option<Vec<UsecasePaintedEdge>>> + 'a;

/// Canonical geometry provided by the facade without transferring the routing backend.
#[cfg(feature = "layout-shoal")]
pub struct UsecaseCanonicalSvg<'a> {
    /// Title placement and whether a solved relationship still crosses its box.
    pub titles: &'a HashMap<String, (LayoutLabel, bool)>,
    pub boundary_order: &'a [(usize, usize)],
    /// For each caption, the boundary paint index of its panel, if any.
    pub panel_captions: &'a [Option<usize>],
    pub paint_edges: &'a UsecaseEdgePainter<'a>,
}

/// Operation context for complete Usecase SVG emission.
pub struct UsecaseSvgContext<'a> {
    diagram_id: SvgId<'a>,
    viewport: RootViewportContext<'a>,
    work_meter: &'a OperationWorkMeter,
    operation: &'a OperationContext,
    native_theme: Option<&'a FamilyTheme>,
    icon_registry: Option<&'a IconRegistry>,
    #[cfg(feature = "native-compact")]
    compact_canvas_background: Option<merman_theme_contract::v2::Color>,
    #[cfg(feature = "layout-shoal")]
    canonical: Option<UsecaseCanonicalSvg<'a>>,
}

impl<'a> UsecaseSvgContext<'a> {
    pub fn new(
        diagram_id: SvgId<'a>,
        viewport: RootViewportContext<'a>,
        work_meter: &'a OperationWorkMeter,
        operation: &'a OperationContext,
        native_theme: Option<&'a FamilyTheme>,
        icon_registry: Option<&'a IconRegistry>,
    ) -> Self {
        Self {
            diagram_id,
            viewport,
            work_meter,
            operation,
            native_theme,
            icon_registry,
            #[cfg(feature = "native-compact")]
            compact_canvas_background: None,
            #[cfg(feature = "layout-shoal")]
            canonical: None,
        }
    }

    #[cfg(feature = "layout-shoal")]
    pub fn with_canonical(mut self, canonical: UsecaseCanonicalSvg<'a>) -> Self {
        self.canonical = Some(canonical);
        self
    }

    #[cfg(feature = "native-compact")]
    pub fn with_canvas_background(
        mut self,
        color: Option<merman_theme_contract::v2::Color>,
    ) -> Self {
        self.compact_canvas_background = color;
        self
    }
}

fn config_bool(
    config: &(impl merman_render_core::config::ConfigLookup + ?Sized),
    path: &[&str],
) -> Option<bool> {
    value_at(config, path).and_then(json_bool)
}

fn dom_part(value: &str) -> String {
    let mut result = String::new();
    let mut replacement = false;
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-') {
            result.push(ch);
            replacement = false;
        } else if !replacement {
            result.push('_');
            replacement = true;
        }
    }
    let result = result.trim_matches('_');
    if result.is_empty() {
        "element".into()
    } else {
        result.into()
    }
}

fn node_shape_size(node: &LayoutNode, plan: &UsecaseNodePlan) -> kurbo::Size {
    #[cfg(feature = "layout-layered")]
    if let Some(size) = plan.layered_ellipse {
        return size;
    }
    #[cfg(not(feature = "layout-layered"))]
    let _ = plan;
    kurbo::Size::new(node.width, node.height)
}

fn element_role_classes(plan: &UsecaseNodePlan, business: bool) -> String {
    format!(
        "usecase-element usecase-{}{}",
        if plan.ellipse { "ellipse" } else { "rect" },
        if business && plan.ellipse {
            " usecase-business usecase-business-shape"
        } else if business {
            " usecase-business"
        } else {
            ""
        }
    )
}

fn accessible_text(text: &str, kind: UsecaseLabelType) -> String {
    match kind {
        UsecaseLabelType::Text => text.to_owned(),
        UsecaseLabelType::Markdown => text::mermaid_markdown_to_lines(text, true)
            .iter()
            .map(|line| {
                line.iter()
                    .map(|word| word.0.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

#[cfg(feature = "layout-shoal")]
fn has_caption_ink(plan: &UsecaseLabelPlan, default_color: &str) -> bool {
    let color = plan
        .styles
        .get("color")
        .map_or(default_color, |color| color.trim_end_matches("!important"));
    !plan.text.trim().is_empty() && !cutout::is_transparent_paint(color)
}

#[cfg(feature = "layout-shoal")]
fn actor_caption_bounds(
    plan: &UsecaseNodePlan,
    caption_top: f64,
    binding: &UsecaseCssBinding,
) -> Option<Rect> {
    let name = has_caption_ink(&plan.label, binding.actor_text.css())
        .then(|| super::actor::name_bounds(plan, caption_top));
    let stereotype = plan
        .stereotype
        .as_ref()
        .filter(|label| has_caption_ink(label, binding.text.css()))
        .map(|label| super::actor::label_bounds(label, caption_top));
    name.into_iter().chain(stereotype).reduce(|a, b| a.union(b))
}

#[cfg(feature = "layout-shoal")]
fn actor_caption(
    theme: &FamilyTheme,
    canvas_override: Option<Color>,
) -> Option<TransparentCanvasCaption> {
    let canvas = canvas_override.or(match &theme.roles.canvas {
        Paint::Solid(color) => Some(*color),
        Paint::LinearGradient(_) => None,
    })?;
    // Actor names use the theme tone even when the host supplies a translucent canvas tint.
    TransparentCanvasCaption::resolve(
        EdgeLabelBackground::Auto,
        canvas,
        Color::TRANSPARENT,
        TransparentCanvasCaption::theme_surface(theme),
    )
}

#[derive(Clone, Copy)]
struct UsecaseLabelRenderContext<'a> {
    config: &'a merman_model::presentation::PresentationConfig,
    measurer: &'a dyn TextMeasurer,
    inline_svg_font: bool,
    uses_canonical_labels: bool,
    #[cfg(feature = "layout-shoal")]
    ink: Option<&'static str>,
}

#[cfg(feature = "layout-shoal")]
impl UsecaseLabelRenderContext<'_> {
    fn with_caption_ink(
        mut self,
        plate: Option<TransparentCanvasCaption>,
        preferred: &UsecaseCssPaint,
    ) -> Self {
        if let Some(plate) = plate {
            self.ink = paint::unowned_ink(preferred, self.config)
                .and_then(|ink| adaptive_text_ink(plate.text_backdrop(ink), ink));
        }
        self
    }
}

enum UsecaseLabelKind<'a> {
    Node(&'a str),
    PositionedNode(&'a str),
    CenteredNode(&'a str),
    Boundary {
        canonical: bool,
    },
    Edge {
        id: &'a str,
        panel_override: bool,
        #[cfg(feature = "layout-shoal")]
        plate: Option<TransparentCanvasCaption>,
    },
}

fn write_label(
    out: &mut impl SvgOutput,
    plan: &UsecaseLabelPlan,
    kind: UsecaseLabelKind<'_>,
    center_x: f64,
    center_y: f64,
    context: UsecaseLabelRenderContext<'_>,
) {
    let UsecaseLabelRenderContext {
        config,
        measurer,
        inline_svg_font,
        uses_canonical_labels,
        #[cfg(feature = "layout-shoal")]
        ink,
    } = context;
    let html = config_bool(config, &["htmlLabels"]).unwrap_or(true);
    let font_family = plan.style.font_family.as_deref().unwrap_or("sans-serif");
    let font_weight = plan.style.font_weight.as_deref().unwrap_or("normal");
    let mut css: String = plan
        .styles
        .iter()
        .map(|(key, value)| {
            let key = if !html && key.eq_ignore_ascii_case("color") {
                "fill"
            } else {
                key.as_str()
            };
            format!(
                "{key}:{} !important;",
                value.trim_end_matches("!important").trim()
            )
        })
        .collect();
    #[cfg(feature = "layout-shoal")]
    if let Some(ink) = ink
        && !plan
            .styles
            .keys()
            .any(|key| key.eq_ignore_ascii_case("color"))
    {
        let property = if html { "color" } else { "fill" };
        let _ = write!(css, "{property}:{ink} !important;");
    }
    if inline_svg_font && !html {
        // Raster consumers without CSS custom properties must paint the font measured by layout.
        // Append resolved values after any relative source declarations.
        let font_style = plan.style.font_style.as_deref().unwrap_or("normal");
        let _ = write!(
            css,
            "font-family:{font_family} !important;font-size:{}px !important;font-weight:{font_weight} !important;font-style:{font_style} !important;",
            fmt(plan.style.font_size)
        );
    }
    let (is_edge_label, panel_override) = match kind {
        UsecaseLabelKind::Edge { panel_override, .. } => (true, panel_override),
        _ => (false, false),
    };
    let is_boundary = matches!(kind, UsecaseLabelKind::Boundary { .. });
    let canonical_boundary = matches!(kind, UsecaseLabelKind::Boundary { canonical: true });
    let positioned_node = matches!(kind, UsecaseLabelKind::PositionedNode(_));
    let center_text = is_edge_label || matches!(kind, UsecaseLabelKind::CenteredNode(_));
    let svg_bbox_y = if !html && (center_text || positioned_node || canonical_boundary) {
        let measure_bbox_y =
            || measurer.measure_svg_create_text_bbox_y_offset_px(&plan.text, &plan.style);
        #[cfg(feature = "layout-layered")]
        let measure_bbox_y = || {
            plan.layered_svg
                .as_ref()
                .map_or_else(measure_bbox_y, |label| label.bbox_y)
        };
        measure_bbox_y()
    } else {
        0.0
    };
    let class_attr = match kind {
        UsecaseLabelKind::Node(class)
        | UsecaseLabelKind::PositionedNode(class)
        | UsecaseLabelKind::CenteredNode(class) => class,
        UsecaseLabelKind::Boundary { .. } => "cluster-label system-boundary-title",
        UsecaseLabelKind::Edge { .. } => "label",
    };
    if let UsecaseLabelKind::Edge {
        id,
        #[cfg(feature = "layout-shoal")]
        plate,
        ..
    } = kind
    {
        let class = if panel_override {
            "edgeLabel usecase-panel-caption"
        } else {
            "edgeLabel"
        };
        let _ = write!(
            out,
            r#"<g class="{class}" transform="translate({},{})">"#,
            fmt(center_x),
            fmt(center_y),
        );
        #[cfg(feature = "layout-shoal")]
        if let Some(plate) = plate {
            let _ = plate.write(
                out,
                Rect::from_center_size((0.0, 0.0), (plan.metrics.width, plan.metrics.height)),
            );
        }
        let _ = write!(
            out,
            r#"<g class="label" data-id="{}" transform="translate({}, {})">"#,
            escape_attr(id),
            fmt(if html { -plan.metrics.width / 2.0 } else { 0.0 }),
            // insertEdgeLabel centers the SVG text bbox, including its local Y offset.
            fmt(-svg_bbox_y - plan.text_metrics.height / 2.0),
        );
    } else if html {
        let _ = write!(
            out,
            r#"<g class="{}" transform="translate({},{})" style="font-family:{};font-size:{}px;font-weight:{}">"#,
            escape_attr(class_attr),
            fmt(center_x - plan.metrics.width / 2.0),
            fmt(center_y - plan.metrics.height / 2.0),
            escape_attr(font_family),
            fmt(plan.style.font_size),
            escape_attr(font_weight)
        );
    } else {
        // Plain labelHelper centers only Y; custom shapes reposition the whole local bbox.
        let x = if is_boundary || positioned_node {
            center_x - plan.metrics.width / 2.0
        } else {
            center_x
        };
        let _ = write!(
            out,
            r#"<g class="{}" transform="translate({},{})" style="{}">"#,
            escape_attr(class_attr),
            fmt(x),
            fmt(center_y - plan.metrics.height / 2.0 - svg_bbox_y),
            escape_attr(&css),
        );
    }
    if html {
        let content = plan.html.as_ref().map_or("", |label| label.xhtml());
        let measured_without_soft_wrap = uses_canonical_labels
            && plan.label_type == UsecaseLabelType::Text
            && plan
                .max_width
                .is_none_or(|width| width <= 0.0 || plan.text_metrics.width < width);
        let text_layout = if measured_without_soft_wrap {
            "display:flex;justify-content:center;white-space:nowrap;"
        } else {
            "display:inline-block;white-space:normal;"
        };
        if !is_edge_label && !is_boundary {
            out.push_str("<rect/>");
        }
        let _ = write!(
            out,
            r#"<foreignObject width="{}" height="{}"{}><div xmlns="http://www.w3.org/1999/xhtml"{} style="{}{text_layout}line-height:1.5;text-align:center;width:{}px"><span class="{}" style="{}">{}</span></div></foreignObject>"#,
            fmt(plan.metrics.width),
            fmt(plan.metrics.height),
            html_label_overflow_attr(true, plan.metrics.width, plan.metrics.height),
            if is_edge_label {
                r#" class="labelBkg""#
            } else {
                ""
            },
            escape_attr(&css),
            fmt(plan.metrics.width),
            if is_edge_label {
                "edgeLabel"
            } else {
                "nodeLabel"
            },
            escape_attr(&css),
            content
        );
    } else {
        if !is_edge_label && !is_boundary {
            out.push_str("<rect/>");
        }
        out.push_str("<g>");
        if is_edge_label && !plan.text.is_empty() {
            let background_style = if panel_override { "fill:none" } else { "" };
            let _ = write!(
                out,
                r#"<rect class="background" style="{background_style}" x="{}" y="{}" width="{}" height="{}"/>"#,
                fmt(-plan.text_metrics.width / 2.0 - 2.0),
                fmt(svg_bbox_y - 2.0),
                fmt(plan.metrics.width),
                fmt(plan.metrics.height),
            );
        } else {
            out.push_str(r#"<rect class="background" style="stroke: none"/>"#);
        }
        // Usecase plain labels are literal text, including strings that resemble HTML.
        match plan.label_type {
            UsecaseLabelType::Text => {
                // prepareUsecaseLayoutData escapes plain labels before createText splits
                // lines and words. Decode those entities only when writing text content,
                // so a literal <br/> remains visible instead of becoming a line break.
                #[cfg(feature = "layout-layered")]
                let prepared_rows = plan.layered_svg.as_ref().map(|label| &label.rows);
                #[cfg(not(feature = "layout-layered"))]
                let prepared_rows: Option<&Vec<Vec<String>>> = None;
                if let Some(rows) = prepared_rows {
                    label::write_svg_text_source_word_lines_with_style(
                        out,
                        rows,
                        &css,
                        center_text,
                        None,
                    );
                } else if canonical_boundary {
                    let source = create_text_source(&plan.text, plan.label_type);
                    let words = text::DeterministicTextMeasurer::normalized_text_lines(&source)
                        .iter()
                        .map(|line| {
                            text::non_markdown_svg_words(line)
                                .map(str::to_owned)
                                .collect()
                        })
                        .collect::<Vec<_>>();
                    label::write_measured_svg_title(out, &words, &css, None, plan.metrics.width);
                } else {
                    label::write_svg_text_from_create_text_source_with_style(
                        out,
                        &create_text_source(&plan.text, plan.label_type),
                        &css,
                        center_text,
                    );
                }
            }
            UsecaseLabelType::Markdown => {
                label::write_svg_text_markdown_wrapped_from_create_text_source_with_style(
                    out,
                    &plan.text,
                    &css,
                    measurer,
                    &plan.style,
                    plan.max_width,
                    center_text,
                );
            }
        }
        out.push_str("</g>");
    }
    out.push_str("</g>");
    if is_edge_label {
        out.push_str("</g>");
    }
}

fn write_edge_label_mask<'a>(
    out: &mut impl SvgOutput,
    diagram_id: SvgId<'_>,
    bounds: root_svg::DiagramBounds,
    positions: impl Iterator<Item = &'a LayoutLabel>,
    y_offset: f64,
) -> Result<bool> {
    let mut positions = positions.peekable();
    if positions.peek().is_none() {
        return Ok(false);
    }
    let _ = write!(
        out,
        r#"<defs><mask id="{diagram_id}_usecase-edge-label-mask" maskUnits="userSpaceOnUse" maskContentUnits="userSpaceOnUse" x="{}" y="{}" width="{}" height="{}"><rect x="{}" y="{}" width="{}" height="{}" fill="white"/>"#,
        fmt(bounds.min_x),
        fmt(bounds.min_y),
        fmt(bounds.width),
        fmt(bounds.height),
        fmt(bounds.min_x),
        fmt(bounds.min_y),
        fmt(bounds.width),
        fmt(bounds.height),
    );
    // Opaque black rectangles subtract the union of the label boxes, including overlaps.
    for position in positions {
        let rect = Rect::from_center_size(
            (position.x, position.y + y_offset),
            (position.width, position.height),
        );
        let _ = write!(
            out,
            r#"<rect x="{}" y="{}" width="{}" height="{}" fill="black"/>"#,
            fmt(rect.x0),
            fmt(rect.y0),
            fmt(rect.width()),
            fmt(rect.height()),
        );
        out.checkpoint()?;
    }
    out.push_str("</mask></defs>");
    out.checkpoint()?;
    Ok(true)
}

fn write_legacy_base_markers(out: &mut impl SvgOutput, diagram_id: SvgId<'_>) -> Result<()> {
    use BaseEdgeMarkerKind::*;

    for kind in [
        PointEnd,
        PointStart,
        PointEndMargin,
        PointStartMargin,
        CircleEnd,
        CircleStart,
        CircleEndMargin,
        CircleStartMargin,
        CrossEnd,
        CrossStart,
        CrossEndMargin,
        CrossStartMargin,
    ] {
        write_base_marker(out, diagram_id, kind, kind.suffix(), None);
    }
    out.checkpoint()
}

fn base_marker_variant(
    arrow: Option<&str>,
    start: bool,
    margin: bool,
) -> Option<BaseEdgeMarkerKind> {
    use BaseEdgeMarkerKind::*;
    let kind = BaseEdgeMarkerKind::from_arrow(arrow, start)?;
    Some(match (kind, margin) {
        (PointEnd, true) => PointEndMargin,
        (PointStart, true) => PointStartMargin,
        (CircleEnd, true) => CircleEndMargin,
        (CircleStart, true) => CircleStartMargin,
        (CrossEnd, true) => CrossEndMargin,
        (CrossStart, true) => CrossStartMargin,
        (kind, _) => kind,
    })
}

fn write_base_marker(
    out: &mut impl SvgOutput,
    diagram_id: SvgId<'_>,
    kind: BaseEdgeMarkerKind,
    suffix: &str,
    paint: Option<&str>,
) {
    let point = kind.suffix().starts_with("point");
    let cross = if kind.cross() { "cross " } else { "" };
    let _ = write!(
        out,
        r#"<marker id="{diagram_id}_usecase-{suffix}" class="marker {cross}usecase"{}"#,
        kind.shape_fragment(),
    );
    if kind.geometry().shape != "polygon" {
        write_marker_paint(out, paint, point);
    }
    out.push_str("/></marker>");
}

fn write_themed_marker(
    out: &mut impl SvgOutput,
    id: &str,
    marker: ThemedArrow,
    ink: &str,
) -> Result<String> {
    out.push_str("<defs>");
    marker.write_definition(out, id, ink)?;
    out.push_str("</defs>");
    Ok(format!("url(#{id})"))
}

fn authored_marker_ink<'a>(
    plan: &'a UsecaseEdgePlan,
    work: &OperationWorkMeter,
) -> Result<Option<&'a str>> {
    work.charge_emit_work(plan.source_style.len().div_ceil(16))?;
    let [stroke] = parse_authored_style(&plan.source_style, ["stroke"], |_| {});
    Ok(stroke.and_then(marker_ink))
}

fn marker_ink(stroke: CssDeclarationWinner<'_>) -> Option<&str> {
    match stroke.value(true) {
        CssCascadedValue::Initial => Some("none"),
        CssCascadedValue::Inherited => None,
        CssCascadedValue::Specified(ink) => (ink.eq_ignore_ascii_case("none")
            || is_safe_browser_css_color_value(ink))
        .then_some(ink),
        CssCascadedValue::Unresolved => None,
    }
}

fn include_native_edge_paint(
    solver: &mut ViewportSolver<'_>,
    path: &str,
    plan: &UsecaseEdgePlan,
    style: MarkerStyle,
    work: &OperationWorkMeter,
) -> Result<()> {
    work.charge_emit_work(path.len())?;
    let Ok(path) = BezPath::from_svg(path) else {
        return Ok(());
    };
    let (Some(first), Some(last)) = (path.segments().next(), path.segments().last()) else {
        return Ok(());
    };
    include_rect(solver, path.bounding_box(), 2.0 * plan.stroke_width())?;
    for (start, segment) in [(true, first.reverse()), (false, last)] {
        if let Some(spec) = plan.themed_arrow(start, style) {
            let tip = segment.end();
            let controls = match segment {
                PathSeg::Line(line) => [line.p0; 3],
                PathSeg::Quad(quad) => [quad.p1, quad.p0, quad.p0],
                PathSeg::Cubic(cubic) => [cubic.p2, cubic.p1, cubic.p0],
            };
            if let Some(lead) = controls.into_iter().find(|&point| point != tip) {
                let direction = tip - lead;
                if let Some(bounds) = spec.bounds([tip.x, tip.y], [direction.x, direction.y]) {
                    solver.include(bounds, 0.0)?;
                }
            }
        }
    }
    Ok(())
}

fn include_rect(solver: &mut ViewportSolver<'_>, rect: Rect, outset: f64) -> Result<()> {
    solver.include(
        Bounds {
            min_x: rect.x0,
            min_y: rect.y0,
            max_x: rect.x1,
            max_y: rect.y1,
        },
        outset,
    )
}

fn write_marker_paint(out: &mut impl SvgOutput, paint: Option<&str>, fill: bool) {
    if let Some(paint) = paint {
        let color = escape_attr(paint);
        let _ = write!(out, r#" stroke="{color}""#);
        if fill {
            let _ = write!(out, r#" fill="{color}""#);
        }
    }
}

fn write_extension_marker(
    out: &mut impl SvgOutput,
    diagram_id: SvgId<'_>,
    suffix: &str,
    start: bool,
    margin: bool,
    paint: Option<&str>,
) {
    let _ = write!(
        out,
        r#"<marker id="{diagram_id}_usecase-{suffix}" class="marker extension usecase""#
    );
    match (start, margin) {
        (true, false) => {
            out.push_str(r#" refX="18" refY="7" markerWidth="20" markerHeight="28" orient="auto" markerUnits="userSpaceOnUse"><path d="M 1,7 L18,13 V 1 Z""#);
        }
        (false, false) => {
            out.push_str(r#" refX="1" refY="7" markerWidth="20" markerHeight="28" markerUnits="userSpaceOnUse" orient="auto"><path d="M 1,1 V 13 L18,7 Z""#);
        }
        (true, true) => {
            out.push_str(r#" refX="18" refY="7" markerWidth="20" markerHeight="28" orient="auto" markerUnits="userSpaceOnUse" viewBox="0 0 20 14"><polygon points="10,7 18,13 18,1" style="stroke-width: 2; stroke-dasharray: 0;""#);
        }
        (false, true) => {
            out.push_str(r#" refX="9" refY="7" markerWidth="20" markerHeight="28" orient="auto" markerUnits="userSpaceOnUse" viewBox="0 0 20 14"><polygon points="10,1 10,13 18,7" style="stroke-width: 2; stroke-dasharray: 0;""#);
        }
    }
    if !margin {
        write_marker_paint(out, paint, false);
    }
    out.push_str("/></marker>");
}

fn measure_diagram_title(
    title: &str,
    binding: &UsecaseCssBinding,
    measurer: &dyn TextMeasurer,
    work: &OperationWorkMeter,
) -> Result<TitleExtents> {
    work.charge_emit_work(title.len())?;
    let style = binding
        .native_title_font
        .as_ref()
        .unwrap_or(&binding.root_font);
    let (left, right) = measurer.measure_svg_title_bbox_x(title, style);
    let (ascent, descent) = text::svg_text_vertical_extents_px(
        measurer,
        title,
        style,
        text::svg_title_bbox_vertical_extents_px(style),
    );
    Ok(TitleExtents {
        left,
        right,
        ascent,
        descent,
    })
}

fn write_diagram_title(out: &mut impl SvgOutput, title: &str, x: f64, y: f64) {
    let _ = write!(
        out,
        r#"<text class="usecaseDiagramTitleText" x="{}" y="{}" text-anchor="middle">{}</text>"#,
        fmt(x),
        fmt(y),
        escape_xml(title)
    );
}

pub fn render_usecase_diagram_svg_model(
    prepared: &UsecasePrepared,
    model: &UsecaseDiagramModel,
    config: &merman_model::presentation::PresentationConfig,
    diagram_title: Option<&str>,
    measurer: &dyn TextMeasurer,
    options: &UsecaseSvgContext<'_>,
) -> Result<root_svg::RootedSvg> {
    let diagram_id = options.diagram_id;
    let cfg = config;
    let css_binding = &prepared.measured.css;
    merman_render_core::require_rough_svg(
        "usecase",
        css_binding.look == "handDrawn"
            || css_binding.edge_look == "handDrawn"
            || css_binding.sketches_edges(),
    )?;
    let native = options.native_theme;
    let layout = prepared.layout();
    let geometry: HashMap<_, _> = layout
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    #[cfg(any(feature = "layout-grid", feature = "layout-layered"))]
    let plans: HashMap<_, _> = prepared
        .measured
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    let source_nodes: HashMap<_, _> = model
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    let boundaries: HashMap<_, _> = model
        .boundaries
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    let notes: HashMap<_, _> = model
        .notes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    let json_nodes: HashMap<_, _> = model
        .json_nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    let relationships: HashMap<_, _> = model
        .relationships
        .iter()
        .map(|edge| (edge.id.as_str(), edge))
        .collect();
    let edge_geometry: HashMap<_, _> = layout
        .edges
        .iter()
        .map(|edge| (edge.id.as_str(), edge))
        .collect();
    let authored_html = shoal_html_labels(config);
    let accessible_source = |text: &str, kind| -> Result<String> {
        if authored_html && kind == UsecaseLabelType::Text {
            accessible_html_text(text, |units| {
                options.work_meter.charge_emit_work(units)?;
                Ok(())
            })
        } else {
            Ok(accessible_text(text, kind))
        }
    };
    let source_labels: HashMap<_, _> = prepared
        .measured
        .nodes
        .iter()
        .map(|plan| -> Result<_> {
            let id = plan.id.as_str();
            let kind = source_nodes
                .get(id)
                .map_or(plan.label.label_type, |node| node.label_type);
            let label = if plan.table.is_some() {
                accessible_text(&plan.source_label, kind)
            } else {
                accessible_source(&plan.source_label, kind)?
            };
            Ok((id, label))
        })
        .collect::<Result<_>>()?;
    let padding = usecase_diagram_padding(cfg);
    let bounds = layout.bounds.clone().unwrap_or(Bounds {
        min_x: 0.0,
        min_y: 0.0,
        max_x: 0.0,
        max_y: 0.0,
    });
    let title = model
        .title
        .as_deref()
        .or(diagram_title)
        .filter(|text| !text.is_empty());
    let title_x = (bounds.min_x + bounds.max_x) / 2.0;
    let mut viewport_bounds = bounds.clone();
    #[cfg(feature = "layout-grid")]
    let grid_edges = prepared
        .grid
        .as_ref()
        .map(|grid| {
            grid::paint_edges(
                prepared,
                grid,
                &geometry,
                &plans,
                &mut viewport_bounds,
                options.work_meter,
            )
        })
        .transpose()?;
    #[cfg(feature = "layout-grid")]
    let uses_grid = grid_edges.is_some();
    #[cfg(not(feature = "layout-grid"))]
    let uses_grid = false;
    #[cfg(feature = "layout-layered")]
    let layered_routes = prepared.layered.as_ref().and_then(|paint| match paint {
        super::layered::Paint::Axes(routes) => Some(routes),
        #[cfg(feature = "layout-dagre")]
        super::layered::Paint::DagreFallback => None,
    });
    #[cfg(feature = "layout-layered")]
    let layered_edges = layered_routes
        .map(|routes| {
            layered::paint_edges(
                prepared,
                routes,
                cfg,
                &geometry,
                &plans,
                &mut viewport_bounds,
                options,
            )
        })
        .transpose()?;
    #[cfg(feature = "layout-layered")]
    let (uses_layered, label_y_offset) = (
        layered_edges.is_some(),
        layered_routes.map_or(0.0, |routes| routes.label_y_offset),
    );
    #[cfg(not(feature = "layout-layered"))]
    let (uses_layered, label_y_offset) = (false, 0.0);
    #[cfg(feature = "layout-shoal")]
    let mut canonical_edges = match &options.canonical {
        Some(canonical) => (canonical.paint_edges)(&mut viewport_bounds)?.map(Vec::into_iter),
        None => None,
    };
    #[cfg(feature = "layout-shoal")]
    if canonical_edges
        .as_ref()
        .is_some_and(|edges| edges.len() != prepared.measured.edges.len())
    {
        return Err(Error::InvalidModel {
            message: "canonical Usecase paint does not match the prepared edges".into(),
        });
    }
    #[cfg(feature = "layout-shoal")]
    let uses_canonical = canonical_edges.is_some();
    #[cfg(not(feature = "layout-shoal"))]
    let uses_canonical = false;
    let mut scene_viewport = (uses_canonical || native.is_some())
        .then(|| -> Result<_> {
            let mut solver = ViewportSolver::new(options.work_meter);
            solver.include(viewport_bounds.clone(), 0.0)?;
            Ok(solver)
        })
        .transpose()?;
    let elevation = native
        .map(|theme| &theme.elevation)
        .filter(|elevation| **elevation != merman_theme_contract::v2::Elevation::Flat);
    let mut depth = Vec::new();
    if let (Some(elevation), Some(solver)) = (elevation, &mut scene_viewport) {
        for (index, plan) in prepared.measured.nodes.iter().enumerate() {
            if plan.table.is_none()
                && !source_nodes
                    .get(plan.id.as_str())
                    .is_some_and(|source| source.kind != UsecaseNodeKind::Actor)
            {
                continue;
            }
            let node = geometry[plan.id.as_str()];
            let size = node_shape_size(node, plan);
            let rect = Rect::from_center_size((0.0, 0.0), size);
            let silhouette = if plan.ellipse {
                Ellipse::from_rect(rect).to_path(0.1)
            } else {
                rect.to_path(0.1)
            };
            solver.include_elevation(rect + kurbo::Vec2::new(node.x, node.y), elevation)?;
            depth.push((index, silhouette, (node.x, node.y)));
        }
    }
    #[cfg(feature = "rough-svg")]
    let sketch_shapes = ((uses_canonical || native.is_some()) && css_binding.look == "handDrawn")
        .then(|| sketch::UsecaseSketch {
            work_meter: options.work_meter,
            randomness: operation_randomness(
                options.operation,
                css_binding.hand_drawn_seed,
                "usecase-shape",
            ),
            bounds: Default::default(),
        });
    let labels = UsecaseLabelRenderContext {
        config,
        measurer,
        inline_svg_font: uses_canonical || native.is_some(),
        uses_canonical_labels: uses_canonical,
        #[cfg(feature = "layout-shoal")]
        ink: None,
    };
    #[cfg(feature = "layout-shoal")]
    let actor_caption = native
        .filter(|_| uses_canonical)
        .and_then(|theme| actor_caption(theme, css_binding.canvas_background));
    #[cfg(feature = "layout-shoal")]
    if let (Some(plate), Some(solver)) = (actor_caption, &mut scene_viewport) {
        options
            .work_meter
            .charge_emit_work(prepared.measured.nodes.len())?;
        for plan in &prepared.measured.nodes {
            let Some(actor) = source_nodes
                .get(plan.id.as_str())
                .filter(|actor| actor.kind == UsecaseNodeKind::Actor)
            else {
                continue;
            };
            let placement = super::actor::ActorPlacement::canonical(plan, actor.actor_type);
            let Some(caption) =
                actor_caption_bounds(plan, placement.placement.caption_top, css_binding)
            else {
                continue;
            };
            let node = geometry[plan.id.as_str()];
            let bounds = plate.footprint(caption) + Vec2::new(node.x, node.y);
            include_rect(solver, bounds, 0.0)?;
        }
    }
    if scene_viewport.is_none()
        && let Some(title) = title
    {
        let TitleExtents {
            left,
            right,
            ascent,
            descent,
        } = measure_diagram_title(title, css_binding, measurer, options.work_meter)?;
        viewport_bounds.min_x = viewport_bounds.min_x.min(title_x - left);
        viewport_bounds.max_x = viewport_bounds.max_x.max(title_x + right);
        viewport_bounds.min_y = viewport_bounds.min_y.min(-ascent);
        viewport_bounds.max_y = viewport_bounds.max_y.max(descent);
    }
    let viewport = root_svg::DiagramBounds::from_extents(
        viewport_bounds.min_x,
        viewport_bounds.min_y,
        viewport_bounds.max_x,
        viewport_bounds.max_y,
        padding,
    );
    let use_max_width = config_bool(cfg, &["usecase", "useMaxWidth"]).unwrap_or(true);
    let spec = root_svg::RootViewportSpec::mermaid(viewport, use_max_width);
    let acc_title_id = model
        .acc_title
        .as_ref()
        .map(|_| format!("chart-title-{diagram_id}"));
    let acc_descr_id = model
        .acc_description
        .as_ref()
        .map(|_| format!("chart-desc-{diagram_id}"));
    let mut chrome = root_svg::RootChrome::new(diagram_id, "usecase");
    chrome.class = Some("usecaseDiagram");
    chrome.aria_labelledby = acc_title_id.as_deref();
    chrome.aria_describedby = acc_descr_id.as_deref();
    #[cfg(all(feature = "layout-layered", feature = "layout-dagre"))]
    if matches!(
        prepared.layered.as_ref(),
        Some(super::layered::Paint::DagreFallback)
    ) {
        chrome.extra_attrs = &[("data-layout-fallback", "dagre")];
    }
    // Keep the root typography properties in Mermaid-compatible SVG. The rules that paint
    // the labels also carry concrete values for static SVG consumers.
    let actor_font = &css_binding.actor_font;
    let usecase_font = &css_binding.usecase_font;
    let actor_font_size = format!("{}px", fmt(actor_font.font_size));
    let usecase_font_size = format!("{}px", fmt(usecase_font.font_size));
    let font_properties = [
        (
            "--mermaid-usecase-actor-font-size",
            actor_font_size.as_str(),
        ),
        (
            "--mermaid-usecase-actor-font-family",
            actor_font.font_family.as_deref().unwrap_or("sans-serif"),
        ),
        (
            "--mermaid-usecase-actor-font-weight",
            actor_font.font_weight.as_deref().unwrap_or("normal"),
        ),
        ("--mermaid-usecase-font-size", usecase_font_size.as_str()),
        (
            "--mermaid-usecase-font-family",
            usecase_font.font_family.as_deref().unwrap_or("sans-serif"),
        ),
        (
            "--mermaid-usecase-font-weight",
            usecase_font.font_weight.as_deref().unwrap_or("normal"),
        ),
    ];
    chrome.custom_properties = &font_properties;
    let mut out = BoundedSvgOutput::new(options.work_meter);
    let document = if scene_viewport.is_some() {
        options.viewport.begin_document(
            &mut out,
            root_svg::DeferredRootSpec::mermaid(use_max_width),
            chrome,
        )?
    } else {
        options.viewport.write_open(&mut out, spec, chrome)?
    };
    if let Some(title) = &model.acc_title {
        let _ = write!(
            out,
            r#"<title id="chart-title-{diagram_id}">{}</title>"#,
            escape_xml(title)
        );
    }
    if let Some(description) = &model.acc_description {
        let _ = write!(
            out,
            r#"<desc id="chart-desc-{diagram_id}">{}</desc>"#,
            escape_xml(description)
        );
    }
    theme::write_css(
        &mut out,
        diagram_id,
        css_binding,
        config,
        uses_canonical,
        uses_grid && native.is_none(),
        #[cfg(feature = "rough-svg")]
        sketch_shapes.is_some(),
        #[cfg(not(feature = "rough-svg"))]
        false,
    )?;
    // Mermaid emits marker wrappers that are observable in strict SVG DOM parity.
    out.push_str("<g>");
    if !uses_canonical && native.is_none() {
        write_legacy_base_markers(&mut out, diagram_id)?;
        out.push_str("<defs>");
        write_extension_marker(&mut out, diagram_id, "extensionStart", true, false, None);
        out.push_str("</defs><defs>");
        write_extension_marker(&mut out, diagram_id, "extensionEnd", false, false, None);
        out.push_str("</defs>");
        write_extension_marker(
            &mut out,
            diagram_id,
            "extensionStart-margin",
            true,
            true,
            None,
        );
        out.push_str("<defs>");
        write_extension_marker(
            &mut out,
            diagram_id,
            "extensionEnd-margin",
            false,
            true,
            None,
        );
        out.push_str("</defs>");
    }
    #[cfg(feature = "layout-layered")]
    let layered_markers = uses_layered
        .then(|| {
            layered::write_marker_variants(
                &mut out,
                diagram_id,
                css_binding,
                &prepared.measured.edges,
                options.work_meter,
            )
        })
        .transpose()?;
    out.push_str(r#"<g class="root"><g class="clusters">"#);
    let mut legacy_boundaries = prepared
        .measured
        .nodes
        .iter()
        .filter(|plan| plan.is_boundary)
        .enumerate();
    #[cfg(feature = "layout-shoal")]
    let mut canonical_boundaries = options
        .canonical
        .as_ref()
        .map(|canonical| canonical.boundary_order.iter());
    #[cfg(feature = "layout-shoal")]
    let mut title_cutouts = Vec::new();
    #[cfg(feature = "layout-shoal")]
    let mut panel_surfaces =
        paint::PanelSurfaces::new(native, css_binding.canvas_background, options.work_meter);
    let transparent = cutout::is_transparent_paint(css_binding.edge_background.css());
    #[cfg(feature = "layout-shoal")]
    let auto_background = uses_canonical
        && native.is_none_or(|theme| theme.form.edge_label_bg == EdgeLabelBackground::Auto)
        && !config.explicit_config_owns_path("themeVariables.edgeLabelBackground");
    #[cfg(feature = "layout-shoal")]
    let panel_captions = options
        .canonical
        .as_ref()
        .filter(|_| auto_background)
        .map_or(&[][..], |canonical| canonical.panel_captions);
    #[cfg(feature = "layout-shoal")]
    let automatic_caption = native
        .filter(|_| auto_background && transparent)
        .and_then(|theme| {
            TransparentCanvasCaption::for_theme(theme, css_binding.canvas_background)
        });
    #[cfg(feature = "layout-shoal")]
    let retain_panel_fills = automatic_caption.is_some() && !panel_captions.is_empty();
    #[cfg(feature = "layout-shoal")]
    let mut panel_fills = Vec::new();
    #[cfg(feature = "layout-shoal")]
    if retain_panel_fills {
        let panel_count = canonical_boundaries.as_ref().map_or(0, |order| order.len());
        options.work_meter.charge_emit_work(panel_count)?;
        panel_fills
            .try_reserve(panel_count)
            .map_err(|_| Error::LayoutAllocationFailed { backend: "usecase" })?;
    }
    #[cfg(feature = "layout-shoal")]
    let default_title_ink = uses_canonical
        .then(|| paint::unowned_ink(&css_binding.title, config))
        .flatten();
    let boundary_plans = std::iter::from_fn(|| {
        #[cfg(feature = "layout-shoal")]
        if let Some(order) = &mut canonical_boundaries {
            return order
                .next()
                .map(|&(color, plan)| (color, &prepared.measured.nodes[plan]));
        }
        legacy_boundaries.next()
    });
    for (color_index, plan) in boundary_plans {
        out.checkpoint()?;
        let node = geometry[plan.id.as_str()];
        let boundary = boundaries[plan.id.as_str()];
        let kind = if plan.package { "package" } else { "rect" };
        let accessible = if uses_layered {
            format!(
                "{kind} system boundary {}",
                accessible_text(&plan.source_label, boundary.label_type)
            )
        } else {
            format!("{kind} system boundary {}", source_labels[plan.id.as_str()])
        };
        let appearance = theme::appearance_attributes(css_binding, Some(color_index));
        let canonical_attributes = if uses_canonical {
            format!(r#" data-et="cluster" data-id="{}""#, escape_attr(&plan.id))
        } else {
            String::new()
        };
        let _ = write!(
            out,
            r#"<g id="{}-usecase-{}" class="cluster usecase-system-boundary usecase-system-boundary-{kind} default system-boundary system-boundary-{kind} {}" data-boundary-type="{kind}"{appearance} data-usecase-id="{}" data-usecase-kind="boundary" role="img" aria-label="{}"{canonical_attributes}>"#,
            dom_part(diagram_id.semantic_str()),
            dom_part(&plan.id),
            escape_attr(&boundary.classes.join(" ")),
            escape_attr(&plan.id),
            escape_attr(&accessible)
        );
        #[cfg(feature = "layout-shoal")]
        let placed_title = options
            .canonical
            .as_ref()
            .and_then(|canonical| canonical.titles.get(&plan.id))
            .map(|(title, _)| title);
        #[cfg(not(feature = "layout-shoal"))]
        let placed_title: Option<&LayoutLabel> = None;
        #[cfg(feature = "layout-layered")]
        let height = if uses_layered {
            layered::boundary_height(node, plan)
        } else {
            node.height
        };
        #[cfg(not(feature = "layout-layered"))]
        let height = node.height;
        let left = node.x - node.width / 2.0;
        let top = node.y - height / 2.0;
        let (tab_left, tab_width, tab_height) = if plan.package {
            package_tab_geometry(left, top, node.width, &plan.label, placed_title)
        } else {
            (left, 0.0, 0.0)
        };
        let write_tab = |out: &mut BoundedSvgOutput<'_>| -> Result<()> {
            if plan.package {
                shapes::write_box(
                    out,
                    "boundary-tab system-boundary-package-tab label-container",
                    (tab_left, top),
                    (tab_width, tab_height),
                    &plan.source_style,
                    #[cfg(feature = "rough-svg")]
                    sketch_shapes
                        .as_ref()
                        .map(|sketch| (sketch, node.id.as_str())),
                    #[cfg(feature = "rough-svg")]
                    Vec2::ZERO,
                )?;
            }
            Ok(())
        };
        if !uses_canonical {
            write_tab(&mut out)?;
        }
        let body_inset = if uses_canonical { 0.0 } else { tab_height };
        shapes::write_box(
            &mut out,
            "boundary-body label-container",
            (left, top + body_inset),
            (node.width, height - body_inset),
            &plan.source_style,
            #[cfg(feature = "rough-svg")]
            sketch_shapes
                .as_ref()
                .map(|sketch| (sketch, node.id.as_str())),
            #[cfg(feature = "rough-svg")]
            Vec2::ZERO,
        )?;
        if uses_canonical {
            write_tab(&mut out)?;
        }
        let title_x = placed_title.map_or_else(
            || {
                if plan.package {
                    left + tab_width / 2.0
                } else {
                    node.x
                }
            },
            |title| title.x,
        );
        let title_y = placed_title.map_or_else(
            || {
                top + if plan.package {
                    tab_height / 2.0
                } else {
                    plan.label.metrics.height / 2.0
                        + config_f64(cfg, &["flowchart", "subGraphTitleMargin", "top"])
                            .unwrap_or(0.0)
                }
            },
            |title| title.y,
        );
        #[cfg(feature = "layout-shoal")]
        let title_bounds = Rect::from_center_size(
            (title_x, title_y),
            (plan.label.metrics.width, plan.label.metrics.height),
        );
        #[cfg(feature = "layout-shoal")]
        let title_ink = if uses_canonical {
            options
                .work_meter
                .charge_emit_work(plan.source_style.len().div_ceil(16))?;
            let fill = paint::ShapeFill::resolve(
                &plan.source_style,
                &css_binding.boundary,
                css_binding.palette_background(color_index),
                config,
            );
            if retain_panel_fills {
                panel_fills.push(fill.map(|fill| fill.over(Color::TRANSPARENT)));
            }
            panel_surfaces.push(
                Rect::from_origin_size((left, top), (node.width, height)),
                plan.package
                    .then(|| Rect::from_origin_size((tab_left, top), (tab_width, tab_height))),
                fill,
            )?;
            paint::label_ink(fill, default_title_ink, |_| {
                panel_surfaces.backdrop(title_bounds)
            })?
        } else {
            None
        };
        #[cfg(feature = "layout-shoal")]
        if uses_canonical
            && title_bounds.width() > 0.0
            && title_bounds.height() > 0.0
            && has_caption_ink(&plan.label, title_ink.unwrap_or(css_binding.title.css()))
        {
            // The painted shaft can graze a title cleared by the routed centerline.
            title_cutouts.push(title_bounds);
        }
        #[cfg(feature = "layout-shoal")]
        let labels = UsecaseLabelRenderContext {
            ink: title_ink,
            ..labels
        };
        write_label(
            &mut out,
            &plan.label,
            UsecaseLabelKind::Boundary {
                canonical: uses_canonical,
            },
            title_x,
            title_y,
            labels,
        );
        out.push_str("</g>");
    }
    out.checkpoint()?;
    let elk = prepared.elk;
    let sketch = (!uses_canonical
        && !uses_layered
        && (css_binding.sketches_edges()
            || ((uses_grid || native.is_some()) && css_binding.edge_look == "handDrawn")))
        .then(|| {
            operation_randomness(
                options.operation,
                css_binding.hand_drawn_seed,
                "usecase-edge",
            )
        });
    let hop_points =
        if elk && sketch.is_none() && config_bool(cfg, &["elk", "lineHops"]) != Some(false) {
            let clone_work = prepared.measured.edges.iter().fold(0usize, |total, plan| {
                total.saturating_add(
                    edge_geometry[plan.id.as_str()]
                        .points
                        .len()
                        .saturating_add(3),
                )
            });
            options.work_meter.charge(clone_work)?;
            prepared
                .measured
                .edges
                .iter()
                .map(|plan| {
                    let mut points = prepared.edge_points(edge_geometry[plan.id.as_str()]);
                    plan.trim_themed_arrows(&mut points, css_binding.marker_style);
                    points
                })
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
    let elk_curve = |edge: &merman_render_core::LayoutEdge| {
        css_binding
            .native_curve()
            .unwrap_or(if edge.points.is_empty() {
                "linear"
            } else {
                "rounded"
            })
    };
    let hop_edges = prepared
        .measured
        .edges
        .iter()
        .zip(&hop_points)
        .map(|(plan, points)| line_hops::LineHopEdge {
            id: plan.id.as_str(),
            points,
            curve: Some(elk_curve(edge_geometry[plan.id.as_str()])),
            arrow_type_start: plan.legacy_marker_name(true, css_binding.marker_style),
            arrow_type_end: plan.legacy_marker_name(false, css_binding.marker_style),
        })
        .collect::<Vec<_>>();
    let hopped_paths = line_hops::elk_line_hop_paths(cfg, &hop_edges, options.work_meter)?;
    out.push_str("</g>");
    if let Some(elevation) = elevation {
        let mut depth_filters = elevation::DepthFilters::default();
        for (index, silhouette, center) in depth {
            let id = format!("{diagram_id}-usecase-{index}");
            let _ = depth_filters.write_depth(&mut out, elevation, &id, &silhouette, center);
            out.checkpoint()?;
        }
    }
    #[cfg(feature = "layout-shoal")]
    let panel_for_caption = |index: usize| panel_captions.get(index).copied().flatten();
    #[cfg(feature = "layout-shoal")]
    let panel_background_override = |index| panel_for_caption(index).is_some();
    #[cfg(not(feature = "layout-shoal"))]
    let panel_background_override = |_: usize| false;
    #[cfg(feature = "layout-shoal")]
    let caption_plate = |index, label: &UsecaseLabelPlan| {
        if label.text.trim().is_empty() {
            return None;
        }
        automatic_caption.map(|plate| {
            panel_for_caption(index)
                .and_then(|panel| panel_fills.get(panel).copied().flatten())
                .map_or(plate, |fill| plate.with_surface(fill))
        })
    };
    #[cfg(feature = "layout-shoal")]
    let caption_cutouts = {
        let edge_captions = if uses_canonical
            && (transparent || {
                options.work_meter.charge_emit_work(panel_captions.len())?;
                panel_captions.iter().any(Option::is_some)
            }) {
            prepared.measured.edges.as_slice()
        } else {
            &[]
        };
        if edge_captions.is_empty() && title_cutouts.is_empty() {
            None
        } else {
            options.work_meter.charge_emit_work(edge_captions.len())?;
            let edge_cutouts = edge_captions
                .iter()
                .enumerate()
                .filter_map(|(index, plan)| {
                    let label = plan
                        .label
                        .as_ref()
                        .filter(|label| !label.text.trim().is_empty())?;
                    let position = edge_geometry[plan.id.as_str()].label.as_ref()?;
                    let bounds = Rect::from_center_size(
                        (position.x, position.y + label_y_offset),
                        (label.metrics.width, label.metrics.height),
                    );
                    if let Some(plate) = caption_plate(index, label) {
                        Some(plate.footprint(bounds))
                    } else {
                        (transparent || panel_background_override(index)).then_some(bounds)
                    }
                });
            Some(cutout::CaptionCutouts::new(
                title_cutouts.into_iter().chain(edge_cutouts),
                options.work_meter,
            )?)
        }
    };
    let mask_positions = || {
        layout.edges.iter().filter_map(|edge| {
            edge.label
                .as_ref()
                .filter(|label| label.width > 0.0 && label.height > 0.0)
        })
    };
    let has_edge_mask = if !uses_canonical && transparent {
        if native.is_some() {
            options.work_meter.charge_emit_work(layout.edges.len())?;
            mask_positions().next().is_some()
        } else {
            write_edge_label_mask(
                &mut out,
                diagram_id,
                viewport,
                mask_positions(),
                label_y_offset,
            )?
        }
    } else {
        false
    };
    let edge_layer_class = if uses_grid || uses_layered {
        "edges edgePaths"
    } else {
        "edgePaths edges"
    };
    if has_edge_mask {
        let _ = write!(
            out,
            r#"<g class="{edge_layer_class}" mask="url(#{diagram_id}_usecase-edge-label-mask)">"#
        );
    } else {
        let _ = write!(out, r#"<g class="{edge_layer_class}">"#);
    }
    let mut native_named_markers = HashSet::new();
    for (edge_index, plan) in prepared.measured.edges.iter().enumerate() {
        out.checkpoint()?;
        let edge = edge_geometry[plan.id.as_str()];
        let data_look = &css_binding.edge_look;
        #[cfg(feature = "layout-shoal")]
        let canonical_edge = canonical_edges.as_mut().and_then(Iterator::next);
        #[cfg(feature = "layout-grid")]
        let grid_edge = grid_edges.as_ref().map(|edges| &edges[edge_index]);
        #[cfg(feature = "layout-layered")]
        let layered_edge = layered_edges.as_ref().map(|edges| &edges[edge_index]);
        let legacy = || -> (Cow<'_, str>, Cow<'_, str>) {
            #[cfg(feature = "layout-layered")]
            if let Some(paint) = layered_edge {
                return (
                    Cow::Borrowed(paint.json.as_str()),
                    Cow::Borrowed(paint.path.as_str()),
                );
            }
            #[cfg(feature = "layout-grid")]
            if let Some(paint) = grid_edge {
                return (
                    Cow::Owned(json_stringify_points(&paint.points)),
                    Cow::Borrowed(paint.path.as_str()),
                );
            }
            let mut points = prepared.edge_points(edge);
            let curve = if elk {
                elk_curve(edge)
            } else {
                css_binding.native_curve().unwrap_or_else(|| {
                    cfg.get_path(&["flowchart", "curve"])
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("basis")
                })
            };
            let data_points = json_stringify_points(&points);
            plan.trim_themed_arrows(&mut points, css_binding.marker_style);
            let path = edge_path::render_path(
                &mut points,
                curve,
                plan.legacy_marker_name(true, css_binding.marker_style),
                plan.legacy_marker_name(false, css_binding.marker_style),
            );
            let path = match hopped_paths.get(plan.id.as_str()) {
                Some(hop) => Cow::Borrowed(hop.as_str()),
                None => Cow::Owned(path),
            };
            (Cow::Owned(data_points), path)
        };
        #[cfg(feature = "layout-shoal")]
        let (data_points, path) = canonical_edge.as_ref().map_or_else(legacy, |painted| {
            (
                Cow::Owned(json_stringify_points(&painted.points)),
                Cow::Borrowed(painted.path.as_str()),
            )
        });
        #[cfg(not(feature = "layout-shoal"))]
        let (data_points, path) = legacy();
        #[cfg(feature = "rough-svg")]
        let rough = if let Some(randomness) = sketch.as_ref().filter(|_| !path.is_empty()) {
            Some(constrained_rough_edge_path(
                &path,
                Default::default(),
                options.work_meter,
                randomness,
            )?)
        } else {
            None
        };
        #[cfg(feature = "rough-svg")]
        let path = rough.as_deref().unwrap_or(&path);
        #[cfg(not(feature = "rough-svg"))]
        let path = path.as_ref();
        if !uses_canonical && let Some(solver) = &mut scene_viewport {
            include_native_edge_paint(
                solver,
                path,
                plan,
                css_binding.marker_style,
                options.work_meter,
            )?;
        }
        let data_points = base64::engine::general_purpose::STANDARD.encode(data_points.as_bytes());
        let relation = relationships
            .get(plan.original_id.as_deref().unwrap_or(&plan.id))
            .copied();
        let label = if let Some(edge) = relation {
            Some(match edge.relationship_type {
                UsecaseRelationshipType::Association => {
                    let label = if uses_grid {
                        edge.label
                            .as_deref()
                            .filter(|label| !label.is_empty())
                            .map(|label| {
                                let kind = edge.label_type.unwrap_or_default();
                                accessible_text(&sanitize_source_label(label, kind, config), kind)
                            })
                    } else {
                        plan.label
                            .as_ref()
                            .map(|label| accessible_source(&label.text, label.label_type))
                            .transpose()?
                    };
                    label.map_or_else(
                        || "association".into(),
                        |label| format!("association {label}"),
                    )
                }
                UsecaseRelationshipType::Include => "include".into(),
                UsecaseRelationshipType::Extend => "extend".into(),
                UsecaseRelationshipType::Generalization => "generalization".into(),
            })
        } else {
            None
        };
        let relation_kind = relation.map_or("note", |edge| match edge.relationship_type {
            UsecaseRelationshipType::Association => "association",
            UsecaseRelationshipType::Include => "include",
            UsecaseRelationshipType::Extend => "extend",
            UsecaseRelationshipType::Generalization => "generalization",
        });
        let role_stroke = match relation_kind {
            "include" => &css_binding.include,
            "extend" => &css_binding.extend,
            _ => &css_binding.line,
        };
        #[cfg(feature = "layout-shoal")]
        let edge_paint = canonical_edge
            .as_ref()
            .map(|painted| {
                panel_surfaces.edge_paint(painted, plan, role_stroke, &css_binding.line, config)
            })
            .transpose()?;
        let margin = if config_string(cfg, &["look"]).as_deref() == Some("neo") && !plan.animated {
            "-margin"
        } else {
            ""
        };
        let mut marker_references = Vec::new();
        for (start, marker) in [(true, &plan.start_marker), (false, &plan.end_marker)] {
            if let Some(marker) = marker {
                let end = if start { "start" } else { "end" };
                #[cfg(feature = "layout-shoal")]
                if let Some((painted, paint)) = canonical_edge.as_ref().zip(edge_paint.as_ref()) {
                    let slot = usize::from(!start);
                    if let Some(marker) = &painted.markers[slot] {
                        let reference = canonical::write_marker(
                            &mut out,
                            diagram_id,
                            marker,
                            start,
                            edge_index,
                            paint.markers[slot],
                            role_stroke.css(),
                        )?;
                        marker_references.push((end, reference));
                    }
                    continue;
                }
                let name = marker.strip_prefix("arrow_").unwrap_or(marker);
                let side = if start { "Start" } else { "End" };
                if let Some(spec) = plan.themed_arrow(start, css_binding.marker_style) {
                    let id = format!("{diagram_id}_usecase-point{side}-native-{edge_index}");
                    let ink =
                        authored_marker_ink(plan, options.work_meter)?.unwrap_or(role_stroke.css());
                    let reference = write_themed_marker(&mut out, &id, spec, ink)?;
                    marker_references.push((end, reference));
                    continue;
                }
                #[cfg(feature = "layout-layered")]
                if let Some(suffix) = layered_markers
                    .as_ref()
                    .and_then(|variants| variants[edge_index][usize::from(!start)].as_deref())
                {
                    marker_references.push((end, format!("url(#{diagram_id}_usecase-{suffix})")));
                    continue;
                }
                let suffix = format!("{name}{side}{margin}");
                if native.is_some() && native_named_markers.insert(suffix.clone()) {
                    out.push_str("<defs>");
                    if name == "extension" {
                        write_extension_marker(
                            &mut out,
                            diagram_id,
                            &suffix,
                            start,
                            !margin.is_empty(),
                            None,
                        );
                    } else if let Some(kind) =
                        base_marker_variant(Some(marker), start, !margin.is_empty())
                    {
                        write_base_marker(&mut out, diagram_id, kind, &suffix, None);
                    }
                    out.push_str("</defs>");
                }
                let reference = format!("url(#{diagram_id}_usecase-{suffix})");
                marker_references.push((end, reference));
            }
        }
        let mut classes = format!(
            "edge-thickness-normal edge-pattern-{} default relationship relationship-{relation_kind}",
            if plan.dotted { "dotted" } else { "solid" }
        );
        if uses_layered && data_look == "handDrawn" {
            classes.push_str(" transition");
        }
        if let Some(edge) = relation {
            for class in &edge.classes {
                classes.push(' ');
                classes.push_str(class);
            }
            if edge.animate || edge.animation.is_some() {
                classes.push_str(match edge.animation {
                    Some(UsecaseAnimation::Slow) => " edge-animation-slow",
                    _ => " edge-animation-fast",
                });
            }
        }
        #[cfg(feature = "layout-shoal")]
        let shaft_outline = edge_paint.as_ref().and_then(|paint| paint.shaft_outline);
        #[cfg(feature = "layout-shoal")]
        let casing_outset = shaft_outline.map_or(0.0, |_| paint::USECASE_CASING_OUTSET);
        #[cfg(feature = "layout-shoal")]
        if let (Some(solver), Some(painted)) = (&mut scene_viewport, canonical_edge.as_ref())
            && casing_outset > 0.0
        {
            let expanded = painted.paint_bounds.inflate(casing_outset, casing_outset);
            solver.include(
                Bounds {
                    min_x: expanded.x0,
                    min_y: expanded.y0,
                    max_x: expanded.x1,
                    max_y: expanded.y1,
                },
                0.0,
            )?;
        }
        #[cfg(feature = "layout-shoal")]
        let (caption_cutout, separate_caption_markers) =
            if let (Some(painted), Some(captions)) = (&canonical_edge, &caption_cutouts) {
                let bounds = painted.paint_bounds.inflate(casing_outset, casing_outset);
                let holes = captions.shaft_holes(
                    path,
                    bounds,
                    painted.stroke_radius + casing_outset,
                    Vec2::ZERO,
                    options.work_meter,
                )?;
                if holes.is_empty() {
                    (None, false)
                } else {
                    let id = format!("{diagram_id}_usecase-edge-label-{edge_index}");
                    cutout::write_defs(&mut out, &id, bounds, 1.0, &holes, options.work_meter)?;
                    // Data points end at the contour. The marker reference can sit behind it.
                    let separate = painted
                        .markers
                        .iter()
                        .zip([painted.points.first(), painted.points.last()])
                        .any(|(marker, contact)| {
                            marker
                                .as_ref()
                                .zip(contact)
                                .is_some_and(|(marker, contact)| {
                                    cutout::marker_overlaps(
                                        &holes,
                                        (contact.x, contact.y).into(),
                                        marker.contact_radius() + casing_outset,
                                    )
                                })
                        });
                    (Some(id), separate)
                }
            } else {
                (None, false)
            };
        #[cfg(feature = "layout-shoal")]
        if let (Some(outline), Some(painted)) = (shaft_outline, &canonical_edge) {
            options
                .work_meter
                .charge_emit_work(path.len().div_ceil(16))?;
            let width = 2.0 * (painted.stroke_radius + casing_outset);
            let _ = write!(
                out,
                r#"<path class="usecase-relationship-casing" aria-hidden="true" pointer-events="none" d="{}" fill="none" stroke="{outline}" stroke-width="{}" stroke-linejoin="round" style="fill:none;stroke:{outline} !important;stroke-width:{}px !important;stroke-linejoin:round;"#,
                path,
                fmt(width),
                fmt(width),
            );
            if plan.dotted {
                let _ = write!(out, "stroke-dasharray:{RELATIONSHIP_DASH};");
            }
            out.push('"');
            if let Some(id) = caption_cutout.as_deref() {
                cutout::write_reference(&mut out, id);
            }
            out.push_str("/>");
            out.checkpoint()?;
        }
        let _ = write!(
            out,
            r#"<path id="{}{}-{}" data-id="{}" data-et="edge" data-edge="true" data-look="{}" data-points="{}" class="{}" d="{}""#,
            if plan.dagre_recursive { "" } else { "usecase-" },
            dom_part(diagram_id.semantic_str()),
            dom_part(&plan.id),
            escape_attr(&plan.id),
            escape_attr(data_look),
            escape_attr(&data_points),
            escape_attr(&classes),
            path
        );
        #[cfg(all(feature = "layout-shoal", feature = "rough-svg"))]
        let _ = write!(
            out,
            "{}",
            merman_render_core::rough_svg::RoughCenterlineAttribute(
                canonical_edge
                    .as_ref()
                    .and_then(|painted| painted.rough_centerline.as_deref())
            )
        );
        if !plan.dagre_recursive {
            let _ = write!(
                out,
                r#" data-usecase-id="{}" data-usecase-kind="{}""#,
                escape_attr(&plan.id),
                if plan.internal {
                    "note-connector"
                } else {
                    "relationship"
                }
            );
        }
        if plan.dagre_recursive {
            // Extracted edges are absent from the top-level LayoutData annotation pass.
        } else if plan.internal {
            out.push_str(" aria-hidden=\"true\"");
        } else {
            let name = if plan.original_id.is_some() {
                plan.id.clone()
            } else {
                format!(
                    "{} from {} to {}",
                    label.unwrap_or_default(),
                    source_labels[plan.source.as_str()],
                    source_labels[plan.target.as_str()]
                )
            };
            let _ = write!(out, r#" role="img" aria-label="{}""#, escape_attr(&name));
        }
        let mut source_style = plan.source_style.clone();
        if plan.dotted {
            let _ = write!(source_style, "stroke-dasharray:{RELATIONSHIP_DASH};");
        }
        #[cfg(feature = "layout-shoal")]
        if let Some(ink) = edge_paint.as_ref().and_then(|paint| paint.stroke) {
            let _ = write!(source_style, "stroke:{ink} !important;");
        }
        // The authored mask encodes offsets along the path before line hops.
        let source_style = if let Some(hopped_d) = hopped_paths.get(plan.id.as_str()) {
            line_hops::rewrite_style_after_line_hop(&source_style, hopped_d, options.work_meter)?
        } else {
            std::borrow::Cow::Borrowed(source_style.as_str())
        };
        #[cfg(feature = "layout-grid")]
        let source_style = match grid_edge {
            Some(paint) => Cow::Owned(grid::path_style(
                plan,
                paint,
                css_binding.marker_style,
                options.work_meter,
            )?),
            None => source_style,
        };
        #[cfg(feature = "layout-layered")]
        let source_style = match layered_edge {
            Some(paint) => Cow::Owned(layered::path_style(
                plan,
                paint,
                css_binding.marker_style,
                options.work_meter,
            )?),
            None => source_style,
        };
        let _ = write!(out, r#" style="{}""#, escape_attr(&source_style));
        #[cfg(feature = "layout-shoal")]
        if let Some(id) = caption_cutout {
            cutout::write_reference(&mut out, id);
            if separate_caption_markers {
                out.push_str("/>");
                cutout::open_marker_carrier(&mut out, path, options.work_meter)?;
                // Keep whole-path effects such as opacity and visibility on the marker carrier.
                let _ = write!(
                    out,
                    r#" style="{};fill:none !important;stroke:none !important;pointer-events:none !important;""#,
                    escape_attr(&source_style),
                );
            }
        }
        for (end, reference) in marker_references {
            let _ = write!(out, r#" marker-{end}="{}""#, escape_attr(&reference));
        }
        out.push_str("/>");
    }
    out.push_str("</g><g class=\"edgeLabels\">");
    for (index, plan) in prepared.measured.edges.iter().enumerate() {
        out.checkpoint()?;
        if let Some(label) = &plan.label {
            let edge = edge_geometry[plan.id.as_str()];
            if let Some(position) = &edge.label {
                let panel_override = panel_background_override(index);
                #[cfg(feature = "layout-shoal")]
                let plate = caption_plate(index, label);
                #[cfg(feature = "layout-shoal")]
                let labels = labels.with_caption_ink(plate, &css_binding.text);
                write_label(
                    &mut out,
                    label,
                    UsecaseLabelKind::Edge {
                        id: &plan.id,
                        panel_override,
                        #[cfg(feature = "layout-shoal")]
                        plate,
                    },
                    position.x,
                    position.y + label_y_offset,
                    labels,
                );
            }
        } else if plan.original_id.is_some() {
            shapes::write_empty_edge_label(&mut out, &plan.id, config);
        }
    }
    out.push_str("</g><g class=\"nodes\">");
    #[cfg(feature = "layout-shoal")]
    let default_ellipse_ink = uses_canonical
        .then(|| paint::unowned_ink(&css_binding.text, config))
        .flatten();
    for (color_index, plan) in prepared
        .measured
        .nodes
        .iter()
        .filter(|plan| !plan.is_boundary)
        .enumerate()
    {
        out.checkpoint()?;
        let node = geometry[plan.id.as_str()];
        if plan.dagre_helper {
            shapes::write_dagre_helper(&mut out, node, config);
            continue;
        }
        #[cfg(feature = "layout-shoal")]
        if uses_canonical
            && options.viewport.fit_ink_width(0.0).is_some()
            && let Some(solver) = &mut scene_viewport
        {
            let bounds = Rect::from_center_size((node.x, node.y), node_shape_size(node, plan));
            include_rect(solver, bounds, plan.stroke_outset())?;
        }
        let source = source_nodes.get(plan.id.as_str()).copied();
        let note = notes.get(plan.id.as_str()).copied();
        let json = json_nodes.get(plan.id.as_str()).copied();
        let (kind, name, classes) = if let Some(source) = source {
            let label = &source_labels[plan.id.as_str()];
            let stereotype = source
                .stereotype
                .as_ref()
                .map(|value| -> Result<_> {
                    let text = sanitize_source_label(value, UsecaseLabelType::Text, config);
                    Ok(format!(
                        ", stereotype {}",
                        accessible_source(&text, UsecaseLabelType::Text)?
                    ))
                })
                .transpose()?
                .unwrap_or_default();
            let business = if source.business { "business " } else { "" };
            let actor = source.kind == UsecaseNodeKind::Actor;
            let variant = match source.actor_type {
                UsecaseActorType::Normal => "",
                UsecaseActorType::Hollow => "hollow ",
                UsecaseActorType::Awesome => "awesome ",
                UsecaseActorType::Icon => "icon ",
            };
            (
                if actor { "actor" } else { "usecase" },
                if actor {
                    format!("{business}{variant}actor {label}{stereotype}")
                } else {
                    format!("{business}use case {label}{stereotype}")
                },
                source.classes.as_slice(),
            )
        } else if let Some(note) = note {
            (
                "note",
                format!(
                    "Note for {}: {}",
                    source_labels[note.target.as_str()],
                    source_labels[plan.id.as_str()]
                ),
                [].as_slice(),
            )
        } else if let Some(json) = json {
            let rows = plan
                .table
                .as_ref()
                .map(|table| {
                    table
                        .rows
                        .iter()
                        .map(|row| format!("{}: {}", row.accessible_key, row.value.text))
                        .collect::<Vec<_>>()
                        .join("; ")
                })
                .unwrap_or_default();
            (
                "json",
                if rows.is_empty() {
                    json.id.clone()
                } else {
                    format!("{}: {rows}", json.id)
                },
                json.classes.as_slice(),
            )
        } else {
            return Err(Error::InvalidModel {
                message: format!("missing Usecase node {}", plan.id),
            });
        };
        let appearance = theme::appearance_attributes(css_binding, source.map(|_| color_index));
        let role_classes = match source {
            Some(node) if node.kind == UsecaseNodeKind::Actor => {
                let variant = match node.actor_type {
                    UsecaseActorType::Normal => "normal",
                    UsecaseActorType::Hollow => "hollow",
                    UsecaseActorType::Awesome => "awesome",
                    UsecaseActorType::Icon => "icon",
                };
                format!(
                    "usecase-actor usecase-actor-{variant}{} usecase-actor-variant usecase-actor-{variant}",
                    if node.business {
                        " usecase-business"
                    } else {
                        ""
                    }
                )
            }
            Some(node) => element_role_classes(plan, node.business),
            None if note.is_some() => "usecase-note".into(),
            None => "usecase-json-table usecase-json-table".into(),
        };
        let canonical_attributes = if uses_canonical {
            format!(r#" data-et="node" data-id="{}""#, escape_attr(&plan.id))
        } else {
            String::new()
        };
        let _ = write!(
            out,
            r#"<g id="{}-usecase-{}"{appearance} class="node default {role_classes} {}" data-usecase-id="{}" data-usecase-kind="{kind}" role="img" aria-label="{}" transform="translate({},{})"{canonical_attributes}>"#,
            dom_part(diagram_id.semantic_str()),
            dom_part(&plan.id),
            escape_attr(&classes.join(" ")),
            escape_attr(&plan.id),
            escape_attr(&name),
            fmt(node.x),
            fmt(node.y)
        );
        #[cfg(feature = "layout-shoal")]
        let labels = UsecaseLabelRenderContext {
            ink: if default_ellipse_ink.is_some() && plan.ellipse {
                options
                    .work_meter
                    .charge_emit_work(plan.source_style.len().div_ceil(16))?;
                let fill = paint::ShapeFill::resolve(
                    &plan.source_style,
                    &css_binding.body,
                    css_binding
                        .rotate
                        .then(|| css_binding.palette_background(color_index))
                        .flatten(),
                    config,
                );
                paint::label_ink(fill, default_ellipse_ink, |fill| {
                    let bounds =
                        Rect::from_center_size((node.x, node.y), node_shape_size(node, plan));
                    Ok(panel_surfaces
                        .backdrop(bounds)?
                        .map(|backdrop| fill.over(backdrop)))
                })?
            } else {
                None
            },
            ..labels
        };
        shapes::write_node(
            &mut out,
            node,
            plan,
            &shapes::UsecaseNodeRenderContext {
                source,
                note: note.is_some(),
                css_binding,
                labels,
                diagram_id,
                options,
                canonical: uses_canonical,
                #[cfg(feature = "layout-shoal")]
                actor_caption,
                #[cfg(feature = "rough-svg")]
                sketch: sketch_shapes.as_ref(),
            },
        )?;
        out.push_str("</g>");
    }
    #[cfg(feature = "layout-grid")]
    if let Some(grid) = &prepared.grid {
        grid::write_labels(
            &mut out,
            prepared,
            grid,
            diagram_id,
            config_bool(cfg, &["htmlLabels"]).unwrap_or(true),
            options.work_meter,
        )?;
    }
    out.push_str("</g></g></g>");
    if let Some(look) = &css_binding.mermaid_look {
        look.defs.write_shadow_defs(&mut out, diagram_id)?;
        look.defs.write_gradient(&mut out, diagram_id)?;
    }
    let document = if let Some(mut solver) = scene_viewport {
        #[cfg(feature = "rough-svg")]
        if let Some(rough) = sketch_shapes
            .as_ref()
            .and_then(|sketch| sketch.bounds.get())
        {
            include_rect(&mut solver, rough, 0.0)?;
        }
        if let Some(title) = title {
            const TITLE_GAP: f64 = 12.0;
            let style = css_binding
                .native_title_font
                .as_ref()
                .unwrap_or(&css_binding.root_font);
            let max_width = options.viewport.fit_ink_width(padding);
            let title =
                MeasuredTitle::prepare(title, style, max_width, measurer, options.work_meter)?;
            let at = solver.place_title(title.extents(), TITLE_GAP)?;
            title.write_text(&mut out, "usecaseDiagramTitleText", at, "")?;
        }
        let bounds = solver.into_bounds().unwrap_or(viewport_bounds);
        let viewport = root_svg::DiagramBounds::from_extents(
            bounds.min_x,
            bounds.min_y,
            bounds.max_x,
            bounds.max_y,
            padding,
        );
        if has_edge_mask {
            write_edge_label_mask(
                &mut out,
                diagram_id,
                viewport,
                mask_positions(),
                label_y_offset,
            )?;
        }
        options.viewport.finish_document(
            &mut out,
            document,
            root_svg::RootViewportSpec::mermaid(viewport, use_max_width),
        )?
    } else {
        if let Some(title) = title {
            write_diagram_title(&mut out, title, title_x, 0.0);
        }
        document
    };
    out.push_str("</svg>");
    document.complete(out.finish()?)
}
