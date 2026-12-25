use std::fmt::Write as _;

use euclid::default::{Box2D, Point2D};
use merman_model::{
    OperationPhase,
    families::c4::{C4DiagramModel, C4Relation},
    runtime::OperationContext,
};
#[cfg(feature = "layout-shoal")]
use merman_render_core::svg_output::cutout::{CaptionCutouts, is_transparent_paint};
use merman_render_core::{
    Bounds, Error, LayoutPoint, Result, entities,
    number_format::{canonical_number as fmt, canonical_number_with_nonfinite},
    resources::OperationWorkMeter,
    root_svg::{self, RootViewportContext},
    svg_css::{PreparedLookDefs, SvgId, available_local_svg_id, scoped_svg_id, scoped_svg_url},
    svg_output::{BoundedSvgOutput, SvgOutput, XmlTextOutput},
    svg_security::{MermaidNavigationSecurity, prepare_mermaid_navigation_href},
    text::{
        DeterministicTextMeasurer, TextMeasurer, line_break::split_mermaid_common_br_lines,
        svg_title_bbox_vertical_extents_px,
    },
    theme_svg::viewport::{MeasuredTitle, ViewportSolver},
    xml::{escape_attr, escape_attr_display, escape_xml, escape_xml_display},
};
#[cfg(feature = "rough-svg")]
use merman_render_core::{
    number_format::canonicalize_number,
    rough_svg::{
        RoughRandomness, closed_path_d_from_points, element_randomness, operation_randomness,
        paths::{RoughGeometryTarget, roughjs_prepare_hand_drawn_stroke_path_for_svg_path},
    },
};
#[cfg(feature = "layout-shoal")]
use merman_theme_contract::v2::EdgeLabelBackground;
use merman_theme_contract::v2::{Color, EdgeStyle};

use super::{
    C4_FRAMED_FRAME_WIDTH, C4_ROUNDED_RADIUS, C4_TECHNOLOGY_GAP, C4BoundaryLayout, C4BoundaryTree,
    C4ConfigView, C4DiagramLayout, C4Look, C4NativeStyle, C4NodeShape, C4PersonOutline,
    C4PreparedArtifact, C4RelLayout, C4ShapeLayout, C4TextBlockLayout, C4TypographyThemePlan,
    boundary_tree::try_vec_with_capacity,
    c4_cap_radius, c4_node_shape, c4_relation_markers, c4_relation_offset, c4_text_row_offset,
    geometry::{C4TextRenderPlan, C4UnifiedTextRows},
    theme::{classic_canvas, literal_color},
    typography::C4PreparedFont,
};
#[cfg(feature = "layout-shoal")]
use super::{C4PaintedShaft, C4RoutedGeometry, C4ShoalSvgRoutes, CLASSIC_SHAFT_OUTLINE_WIDTH};

#[cfg(feature = "layout-shoal")]
pub(super) mod relation_paint;
#[cfg(feature = "layout-shoal")]
pub(super) mod routed;

// C4 diagram SVG renderer implementation (split from parity.rs).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum C4PaintItem {
    Shape(usize),
    BoundaryBackground(usize),
    Boundary(usize),
}

#[derive(Debug, Clone, Copy)]
enum C4PaintVisit {
    EnterBoundary(usize),
    PaintBoundary(usize),
}

pub(super) fn c4_paint_order(
    tree: &C4BoundaryTree,
    layout: &C4DiagramLayout,
    work: &OperationWorkMeter,
) -> Result<Vec<C4PaintItem>> {
    let root = tree.root();
    let count = layout
        .shapes
        .len()
        .saturating_add(layout.boundaries.len().saturating_sub(1).saturating_mul(2));
    work.charge_emit_work(count)?;
    let mut order = try_vec_with_capacity(count)?;
    let mut stack = try_vec_with_capacity(layout.boundaries.len())?;
    stack.push(C4PaintVisit::EnterBoundary(root));

    while let Some(visit) = stack.pop() {
        match visit {
            C4PaintVisit::EnterBoundary(index) => {
                if index != root {
                    order.push(C4PaintItem::BoundaryBackground(index));
                    stack.push(C4PaintVisit::PaintBoundary(index));
                }
                stack.extend(
                    tree.boundaries[index]
                        .iter()
                        .rev()
                        .copied()
                        .map(C4PaintVisit::EnterBoundary),
                );
                order.extend(tree.shapes[index].iter().copied().map(C4PaintItem::Shape));
            }
            C4PaintVisit::PaintBoundary(index) => {
                order.push(C4PaintItem::Boundary(index));
            }
        }
    }

    Ok(order)
}

fn write_c4_css_with_typography(
    out: &mut impl SvgOutput,
    diagram_id: impl std::fmt::Display + Copy,
    typography: &C4TypographyThemePlan,
) -> Result<()> {
    let common = typography.common_css();
    common.write_prefix(out, diagram_id)?;
    out.checkpoint()?;
    let person_border = typography.person_border();
    let person_bkg = typography.person_background();
    let _ = write!(
        out,
        r#"#{} .person{{stroke:{};fill:{};}}"#,
        diagram_id, person_border, person_bkg
    );
    out.checkpoint()?;
    // Mermaid's C4 stylesheet emits one type-specific label rule before the shared label rules.
    // The unified label renderer below relies on these selectors for the configured per-element
    // font family, size and weight; the inherited theme typography remains the root fallback.
    for (type_name, style) in typography.standard_element_styles() {
        let font = &style.font.measurement_style;
        let family = &style.font.css_font_family;
        let weight = font.font_weight.as_deref().unwrap_or("normal");
        let _ = write!(
            out,
            r#"#{} .c4-shape.c4-{} .label{{"#,
            diagram_id, type_name,
        );
        if !family.is_empty() {
            let _ = write!(out, "font-family:{family};");
        }
        if let Some(size) = style.font.element_font_size_css() {
            let _ = write!(out, "font-size:{size};");
        }
        let _ = write!(out, "font-weight:{weight};}}");
        out.checkpoint()?;
    }
    let _ = write!(
        out,
        r#"#{} .c4-shape .label,#{} .c4-shape .label text{{color:inherit;fill:currentColor;}}#{} .c4-shape .label .c4-name{{font-weight:bold;}}#{} .c4-shape .label .c4-type{{font-size:0.75em;}}#{} .c4-shape .label .c4-descr{{font-size:0.82em;}}#{} .c4-shape .basic,#{} .c4-shape rect,#{} .c4-shape path,#{} .c4-shape circle,#{} .c4-shape ellipse,#{} .c4-shape line{{stroke-width:2px;}}"#,
        diagram_id,
        diagram_id,
        diagram_id,
        diagram_id,
        diagram_id,
        diagram_id,
        diagram_id,
        diagram_id,
        diagram_id,
        diagram_id,
        diagram_id,
    );
    out.checkpoint()?;
    if let Some(native) = typography.native_style() {
        let _ = write!(
            out,
            "#{diagram_id} .c4-shape .basic,#{diagram_id} .c4-shape rect,\
             #{diagram_id} .c4-shape path,#{diagram_id} .c4-shape circle,\
             #{diagram_id} .c4-shape ellipse,#{diagram_id} .c4-shape line{{stroke-width:{}px;}}",
            fmt(native.shape_width),
        );
        out.checkpoint()?;
    }
    common.write_root(out, diagram_id, diagram_id)?;
    out.checkpoint()
}

struct C4TspanText<'a> {
    /// Prepared wrapLabel output; unlike unified labels, these rows carry no word markup.
    content: &'a str,
    line_count: usize,
    x: f64,
    y: f64,
    width: f64,
    font_family: &'a str,
    font_size: f64,
    font_weight: &'a str,
    attrs: &'a [(&'a str, &'a str)],
    shoal: bool,
    row_widths: &'a [f64],
}

fn c4_write_text_by_tspan(out: &mut impl SvgOutput, text: C4TspanText<'_>) -> Result<()> {
    let C4TspanText {
        content,
        line_count,
        x,
        y,
        width,
        font_family,
        font_size,
        font_weight,
        attrs,
        shoal,
        row_widths,
    } = text;
    let x = x + width / 2.0;

    out.checkpoint()?;
    let lines = split_mermaid_common_br_lines(content);
    if lines.len() != line_count {
        return Err(Error::InvalidModel {
            message: "C4 legacy text rows do not match their prepared layout".to_owned(),
        });
    }
    let alignment = if shoal {
        ""
    } else {
        r#" alignment-baseline="mathematical""#
    };

    for (i, line) in lines.iter().enumerate() {
        let dy = c4_text_row_offset(i, line_count, font_size);
        let dy_s = fmt(dy);

        let _ = write!(
            out,
            r#"<text x="{}" y="{}" dominant-baseline="middle""#,
            canonical_number_with_nonfinite(x),
            canonical_number_with_nonfinite(y)
        );
        out.checkpoint()?;
        for (k, v) in attrs {
            let _ = write!(out, r#" {k}="{}""#, escape_attr_display(v));
            out.checkpoint()?;
        }
        let _ = write!(
            out,
            r#" style="text-anchor: middle; font-size: {}px; font-weight: {}; font-family: {};"><tspan dy="{}"{alignment}"#,
            font_size,
            escape_attr_display(font_weight),
            escape_attr_display(font_family),
            dy_s,
        );
        if let Some(&width) = row_widths.get(i).filter(|w| w.is_finite() && **w > 0.0) {
            let _ = write!(
                out,
                r#" textLength="{}" lengthAdjust="spacingAndGlyphs""#,
                fmt(width)
            );
        }
        let _ = write!(out, ">{}</tspan></text>", escape_xml_display(line));
        out.checkpoint()?;
    }

    Ok(())
}

type C4BoundarySections<'a> = [(
    Option<&'a C4TextBlockLayout>,
    &'a C4PreparedFont,
    &'static str,
); 3];

pub(super) fn c4_boundary_sections<'a>(
    boundary: &'a C4BoundaryLayout,
    typography: &'a C4TypographyThemePlan,
) -> C4BoundarySections<'a> {
    let fonts = typography.boundary_fonts();
    [
        (Some(&boundary.label), &fonts.name, "bold"),
        (
            boundary.ty.as_ref().filter(|b| !b.text.trim().is_empty()),
            &fonts.ty,
            "normal",
        ),
        (
            boundary
                .descr
                .as_ref()
                .filter(|b| !b.text.trim().is_empty()),
            &fonts.descr,
            "normal",
        ),
    ]
}

pub(super) fn c4_boundary_title_background_bounds(
    sections: &[(Option<&C4TextBlockLayout>, &C4PreparedFont, &str)],
    label_origin: Point2D<f64>,
    context: &C4SvgContext<'_>,
) -> Result<Option<Box2D<f64>>> {
    let fallback_measurer = DeterministicTextMeasurer::default();
    let measurer = context
        .legacy_boundary_measurer
        .unwrap_or(&fallback_measurer);

    let mut ink: Option<Box2D<f64>> = None;
    for &(block, font, _) in sections {
        let Some(block) = block else { continue };
        let style = &font.measurement_style;
        if style.font_size <= 0.0 {
            continue;
        }
        context
            .work_meter
            .charge_emit_work(block.text.len().saturating_add(block.line_count))?;
        let font_size = font.css_font_size_px.expect("C4 boundary font size");
        let (ascent, descent) = svg_title_bbox_vertical_extents_px(style);
        let rows = split_mermaid_common_br_lines(&block.text);
        for (row, line) in rows
            .iter()
            .enumerate()
            .filter(|(_, line)| !line.trim().is_empty())
        {
            let width = measurer.measure_svg_tspan_text_bbox_width_px(line, style);
            let height = measurer.measure_svg_tspan_text_bbox_height_px(line, style);
            let (width, height) = if context.legacy_boundary_measurer.is_none() {
                (
                    width.max(block.width),
                    height.max(block.height / block.line_count.max(1) as f64),
                )
            } else {
                (width, height)
            };
            let (top, bottom) = measurer
                .measure_svg_raw_text_middle_bbox_y_offset_px(line, style)
                .map_or(
                    (-ascent.max(height / 2.0), descent.max(height / 2.0)),
                    |top| (top, top + height),
                );
            let y = label_origin.y + block.y + c4_text_row_offset(row, block.line_count, font_size);
            let row = Box2D::new(
                Point2D::new(label_origin.x - width / 2.0, y + top),
                Point2D::new(label_origin.x + width / 2.0, y + bottom),
            );
            ink = Some(ink.map_or(row, |ink| ink.union(&row)));
        }
    }
    Ok(ink.map(|ink| ink.inflate(6.0, 3.0)))
}

fn write_c4_base_defs(out: &mut impl SvgOutput, diagram_id: SvgId<'_>) -> Result<()> {
    const PINNED_C4_DATABASE_SYMBOL_D: &str = include_str!("c4_database_d_11_16_0.txt");

    let _ = write!(
        out,
        r#"<defs><symbol id="{}" width="24" height="24"><path transform="scale(.5)" d="M2 2v13h20v-13h-20zm18 11h-16v-9h16v9zm-10.228 6l.466-1h3.524l.467 1h-4.457zm14.228 3h-24l2-6h2.104l-1.33 4h18.45l-1.297-4h2.073l2 6zm-5-10h-14v-7h14v7z"/></symbol></defs>"#,
        escape_attr_display(scoped_svg_id(diagram_id, "computer"))
    );
    out.checkpoint()?;
    let _ = write!(
        out,
        r#"<defs><symbol id="{}" fill-rule="evenodd" clip-rule="evenodd"><path transform="scale(.5)" d="{}"/></symbol></defs>"#,
        escape_attr_display(scoped_svg_id(diagram_id, "database")),
        escape_attr(PINNED_C4_DATABASE_SYMBOL_D.trim())
    );
    out.checkpoint()?;
    let _ = write!(
        out,
        r#"<defs><symbol id="{}" width="24" height="24"><path transform="scale(.5)" d="M12 2c5.514 0 10 4.486 10 10s-4.486 10-10 10-10-4.486-10-10 4.486-10 10-10zm0-2c-6.627 0-12 5.373-12 12s5.373 12 12 12 12-5.373 12-12-5.373-12-12-12zm5.848 12.459c.202.038.202.333.001.372-1.907.361-6.045 1.111-6.547 1.111-.719 0-1.301-.582-1.301-1.301 0-.512.77-5.447 1.125-7.445.034-.192.312-.181.343.014l.985 6.238 5.394 1.011z"/></symbol></defs>"#,
        escape_attr_display(scoped_svg_id(diagram_id, "clock"))
    );
    out.checkpoint()
}

fn write_c4_relation_arrows(
    out: &mut impl SvgOutput,
    diagram_id: SvgId<'_>,
    [head, end]: [&str; 2],
    [start_fill, end_fill]: [Option<&str>; 2],
) -> Result<()> {
    for (id, ref_x, path, fill) in [
        (head, 9, "M 0 0 L 10 5 L 0 10 z", end_fill),
        (end, 1, "M 10 0 L 0 5 L 10 10 z", start_fill),
    ] {
        let _ = write!(
            out,
            r#"<defs><marker id="{}" refX="{ref_x}" refY="5" markerUnits="userSpaceOnUse" markerWidth="12" markerHeight="12" orient="auto"><path d="{path}""#,
            escape_attr_display(scoped_svg_id(diagram_id, id))
        );
        if let Some(fill) = fill {
            let _ = write!(out, r#" fill="{}""#, escape_attr_display(fill));
        }
        out.push_str("/></marker></defs>");
        out.checkpoint()?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) struct RelationInk<'a> {
    pub(super) color: &'a str,
    pub(super) outline: Option<Color>,
}

fn write_classic_c4_relation_arrows_with_ink(
    out: &mut impl SvgOutput,
    diagram_id: SvgId<'_>,
    [arrowhead, arrowend]: [&str; 2],
    [start_ink, end_ink]: [RelationInk<'_>; 2],
    is_shoal: bool,
) -> Result<()> {
    out.push_str("<defs>");
    for (id, refs, path, ink) in [
        (arrowhead, ["9", "9.5"], "M 0 0 L 10 5 L 0 10 z", end_ink),
        (arrowend, ["1", "0.5"], "M 10 0 L 0 5 L 10 10 z", start_ink),
    ] {
        let stroke_color = ink.color;
        let stroke = stroke_color.trim();
        let visible_stroke = !stroke.is_empty()
            && !stroke.eq_ignore_ascii_case("none")
            && !stroke.eq_ignore_ascii_case("transparent");
        let (ref_x, marker_geometry, stroke_geometry) = if is_shoal && visible_stroke {
            (
                refs[1],
                r#" overflow="visible""#,
                r#" stroke-linejoin="round" stroke-width="1""#,
            )
        } else {
            (refs[0], "", "")
        };
        let outline = ink.outline.map(|color| color.to_string());
        let _ = write!(
            out,
            r#"<marker id="{}" refX="{ref_x}" refY="5" markerUnits="userSpaceOnUse" markerWidth="12" markerHeight="12" orient="auto"{marker_geometry}><path d="{path}" fill="{}" stroke="{}"{stroke_geometry}/></marker>"#,
            escape_attr_display(scoped_svg_id(diagram_id, id)),
            escape_attr_display(stroke_color),
            escape_attr_display(outline.as_deref().unwrap_or(stroke_color)),
        );
        out.checkpoint()?;
    }
    out.push_str("</defs>");
    out.checkpoint()
}

fn inset_relation_terminal(at: &LayoutPoint, toward: [f64; 2], inset: f64) -> LayoutPoint {
    let [dx, dy] = [toward[0] - at.x, toward[1] - at.y];
    let length = dx.hypot(dy);
    if inset <= 0.0 || !length.is_finite() || length == 0.0 {
        return at.clone();
    }
    let fraction = (inset / length).min(0.5);
    LayoutPoint {
        x: dx.mul_add(fraction, at.x),
        y: dy.mul_add(fraction, at.y),
    }
}

pub(super) enum C4RelationShaft {
    Line([f64; 2], [f64; 2]),
    Quadratic([f64; 2], [f64; 2], [f64; 2]),
    Orthogonal([f64; 2], f64, [f64; 2]),
}

pub(super) fn c4_relation_shaft(
    relation: &C4RelLayout,
    index: usize,
    edge_style: Option<EdgeStyle>,
    trim: [f64; 2],
) -> C4RelationShaft {
    let start = &relation.start_point;
    let end = &relation.end_point;
    let inset = |a, b| {
        let [a, b] = [
            inset_relation_terminal(start, a, trim[0]),
            inset_relation_terminal(end, b, trim[1]),
        ];
        ([a.x, a.y], [b.x, b.y])
    };
    let straight = match edge_style {
        Some(EdgeStyle::Straight) => true,
        Some(EdgeStyle::Curved | EdgeStyle::Orthogonal) => false,
        Some(EdgeStyle::Sketch) | None => index == 0,
    };
    if straight {
        let (a, b) = inset([end.x, end.y], [start.x, start.y]);
        C4RelationShaft::Line(a, b)
    } else if edge_style == Some(EdgeStyle::Orthogonal) {
        let mid_x = (start.x + end.x) / 2.0;
        let (first, last) = if start.x == end.x {
            ([end.x, end.y], [start.x, start.y])
        } else {
            ([mid_x, start.y], [mid_x, end.y])
        };
        let (a, b) = inset(first, last);
        C4RelationShaft::Orthogonal(a, mid_x, b)
    } else {
        let cx = start.x + (end.x - start.x) / 2.0 - (end.x - start.x) / 4.0;
        let cy = start.y + (end.y - start.y) / 2.0;
        let control = [cx, cy];
        let (a, b) = inset(control, control);
        C4RelationShaft::Quadratic(a, control, b)
    }
}

pub(super) fn c4_relation_label_origin(relation: &C4RelLayout) -> [f64; 2] {
    let start = &relation.start_point;
    let end = &relation.end_point;
    [
        start.x.min(end.x)
            + (end.x - start.x).abs() / 2.0
            + c4_relation_offset(relation.offset_x.as_ref()),
        start.y.min(end.y)
            + (end.y - start.y).abs() / 2.0
            + c4_relation_offset(relation.offset_y.as_ref()),
    ]
}

fn write_c4_relation_defs(
    out: &mut impl SvgOutput,
    diagram_id: SvgId<'_>,
    arrow_fill: Option<&str>,
    native_marker_ink: Option<&str>,
) -> Result<()> {
    write_c4_relation_arrows(
        out,
        diagram_id,
        ["arrowhead", "arrowend"],
        [native_marker_ink.or(arrow_fill); 2],
    )?;
    if let Some(ink) = native_marker_ink {
        let escaped_ink = escape_attr(ink);
        let _ = write!(
            out,
            r##"<defs><marker id="{}" markerWidth="15" markerHeight="8" orient="auto" refX="16" refY="4"><path fill="{ink}" stroke="{ink}" stroke-width="1px" d="M 9,2 V 6 L16,4 Z" style="stroke-dasharray: 0, 0;"/><path fill="none" stroke="{ink}" stroke-width="1px" d="M 0,1 L 6,7 M 6,1 L 0,7" style="stroke-dasharray: 0, 0;"/></marker></defs>"##,
            escape_attr_display(scoped_svg_id(diagram_id, "crosshead")),
            ink = escaped_ink,
        );
        out.checkpoint()?;
        let _ = write!(
            out,
            r#"<defs><marker id="{}" refX="18" refY="7" markerWidth="20" markerHeight="28" orient="auto"><path fill="{}" d="M 18,7 L9,13 L14,7 L9,1 Z"/></marker></defs>"#,
            escape_attr_display(scoped_svg_id(diagram_id, "filled-head")),
            escaped_ink,
        );
        return out.checkpoint();
    }
    let _ = write!(
        out,
        r##"<defs><marker id="{}" markerWidth="15" markerHeight="8" orient="auto" refX="16" refY="4"><path fill="black" stroke="#000000" stroke-width="1px" d="M 9,2 V 6 L16,4 Z" style="stroke-dasharray: 0, 0;"/><path fill="none" stroke="#000000" stroke-width="1px" d="M 0,1 L 6,7 M 6,1 L 0,7" style="stroke-dasharray: 0, 0;"/></marker></defs>"##,
        escape_attr_display(scoped_svg_id(diagram_id, "crosshead"))
    );
    out.checkpoint()?;
    let _ = write!(
        out,
        r#"<defs><marker id="{}" refX="18" refY="7" markerWidth="20" markerHeight="28" orient="auto"><path d="M 18,7 L9,13 L14,7 L9,1 Z"/></marker></defs>"#,
        escape_attr_display(scoped_svg_id(diagram_id, "filled-head"))
    );
    out.checkpoint()
}

fn write_relation_markers(
    out: &mut impl SvgOutput,
    diagram_id: SvgId<'_>,
    [start, end]: [Option<&str>; 2],
) -> Result<()> {
    for (attribute, marker) in [("marker-end", end), ("marker-start", start)] {
        if let Some(marker) = marker {
            let _ = write!(
                out,
                r#" {attribute}="{}""#,
                escape_attr_display(scoped_svg_url(diagram_id, marker)),
            );
            out.checkpoint()?;
        }
    }
    Ok(())
}

fn open_relation_metadata(
    out: &mut impl SvgOutput,
    relation: &C4Relation,
    navigation_security: MermaidNavigationSecurity,
) -> Result<&'static str> {
    let link_security = if navigation_security == MermaidNavigationSecurity::RelativeOnly {
        MermaidNavigationSecurity::RelativeOnly
    } else {
        MermaidNavigationSecurity::Sanitized
    };
    let href = relation
        .link
        .as_ref()
        .and_then(serde_json::Value::as_str)
        .and_then(|url| prepare_mermaid_navigation_href(url, link_security))
        .filter(|href| !href.as_serialized_str().is_empty());
    let description = relation
        .descr
        .as_ref()
        .map(|text| text.as_str())
        .filter(|text| !text.trim().is_empty());
    let closing = if let Some(href) = href {
        let _ = write!(
            out,
            r#"<a class="c4-relation-link" xlink:href="{}">"#,
            href.as_serialized_str()
        );
        "</a>"
    } else if description.is_some() {
        out.push_str(r#"<g class="c4-relation">"#);
        "</g>"
    } else {
        return Ok("");
    };
    if let Some(description) = description {
        let _ = write!(out, "<title>{}</title>", escape_xml_display(description));
    }
    out.checkpoint()?;
    Ok(closing)
}

fn reserved_definition_id(id: &str, indexed_relations: bool, label_cutouts: bool) -> bool {
    matches!(
        id,
        "computer" | "database" | "clock" | "arrowhead" | "arrowend" | "crosshead" | "filled-head"
    ) || (indexed_relations
        && id
            .strip_prefix("arrowhead-")
            .or_else(|| id.strip_prefix("arrowend-"))
            .is_some_and(is_relation_index))
        || (label_cutouts
            && id
                .strip_prefix("c4-rel-")
                .and_then(|part| part.strip_suffix("-label-cutout"))
                .is_some_and(is_relation_index))
}

fn is_relation_index(index: &str) -> bool {
    !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit())
}

pub(super) fn c4_is_external(type_c4_shape: &str) -> bool {
    type_c4_shape.starts_with("external_")
}

fn c4_shape_classes(type_c4_shape: &str) -> String {
    let mut classes = format!("c4-shape c4-{type_c4_shape}");
    if c4_is_external(type_c4_shape) {
        classes.push_str(" c4-external");
    }
    classes
}

pub(super) fn c4_node_label_sections(shape: &C4ShapeLayout) -> [Option<&C4TextBlockLayout>; 3] {
    [
        (!shape.label.text.trim().is_empty()).then_some(&shape.label),
        Some(&shape.type_block),
        shape.descr.as_ref(),
    ]
}

pub(super) fn c4_node_label_geometry(
    shape: &C4ShapeLayout,
    kind: C4NodeShape,
    padding: f64,
    sections: &[Option<&C4TextBlockLayout>],
) -> (f64, [f64; 2]) {
    let width = sections
        .iter()
        .flatten()
        .map(|block| block.width)
        .fold(0.0, f64::max);
    let height = sections
        .iter()
        .flatten()
        .map(|block| block.height)
        .sum::<f64>()
        + 3.0 * sections.iter().flatten().count().saturating_sub(1) as f64;
    let (dx, dy) = match kind {
        C4NodeShape::Person => {
            let head_radius = super::c4_person_head_radius(shape.width);
            let overlap = head_radius * 0.27;
            let body_height = (shape.height - 2.0 * head_radius + overlap).max(1.0);
            let body_top = -shape.height / 2.0 + 2.0 * head_radius - overlap;
            (0.0, body_top + body_height / 2.0)
        }
        C4NodeShape::Cylinder => (0.0, padding / 1.5),
        C4NodeShape::HorizontalCylinder => (-c4_cap_radius(shape.height), 0.0),
        C4NodeShape::Rounded | C4NodeShape::Framed => (0.0, 0.0),
    };
    // Keep the cylinder's padding addition after centering, as in the SVG label transform.
    let y = if kind == C4NodeShape::Person {
        dy - height / 2.0
    } else {
        -height / 2.0 + dy
    };
    (width, [-width / 2.0 + dx, y])
}

pub(super) fn c4_unified_section_offset(
    block: &C4TextBlockLayout,
    plan: &C4UnifiedTextRows,
    total_width: f64,
    section_y: f64,
) -> [f64; 2] {
    [
        total_width / 2.0 - plan.bbox_x - block.width / 2.0,
        section_y - plan.bbox_y,
    ]
}

pub(super) fn c4_unified_row_y_em(index: usize) -> f64 {
    index as f64 * 1.1 - 0.1
}

#[allow(clippy::too_many_arguments)]
fn c4_write_unified_section(
    out: &mut impl SvgOutput,
    class: &str,
    block: &C4TextBlockLayout,
    total_width: f64,
    section_y: f64,
    color: &str,
) {
    let Some(C4TextRenderPlan::Unified(plan)) = block.render_plan.as_ref() else {
        return;
    };
    if plan.rows.is_empty() || block.text.trim().is_empty() {
        return;
    }

    let [section_x, section_y] = c4_unified_section_offset(block, plan, total_width, section_y);
    let _ = write!(
        out,
        r#"<g class="{}" transform="translate({}, {})"><g><rect class="background" style="stroke: none"/><text y="-10.1" style="fill:{} !important">"#,
        class,
        fmt(section_x),
        fmt(section_y),
        escape_attr(color),
    );
    for (index, row) in plan.rows.iter().enumerate() {
        let y = c4_unified_row_y_em(index);
        let _ = write!(
            out,
            r#"<tspan class="text-outer-tspan row" x="0" y="{}em" dy="1.1em" text-anchor="middle">"#,
            fmt(y),
        );
        for (word_index, word) in row.words.iter().enumerate() {
            let visible = entities::decode_svg_text_content_entities(word);
            let prefix = if word_index == 0 { "" } else { " " };
            let _ = write!(
                out,
                r#"<tspan class="text-inner-tspan">{}{}</tspan>"#,
                prefix,
                escape_xml(visible.as_ref()),
            );
        }
        out.push_str("</tspan>");
    }
    out.push_str("</text></g></g>");
}

#[cfg(feature = "rough-svg")]
const C4_HAND_DRAWN_ROUGHNESS: f32 = 0.7;

#[cfg(feature = "rough-svg")]
fn c4_rounded_rect_path_d(width: f64, height: f64, radius: f64, canonical: bool) -> String {
    let width = width.max(1.0);
    let height = height.max(1.0);
    let radius = radius.min(width / 2.0).min(height / 2.0).max(0.0);
    let left = -width / 2.0;
    let right = width / 2.0;
    let top = -height / 2.0;
    let bottom = height / 2.0;
    if canonical {
        if radius == 0.0 {
            return format!(
                "M{} {}H{}V{}H{}Z",
                fmt(left),
                fmt(top),
                fmt(right),
                fmt(bottom),
                fmt(left),
            );
        }
        return format!(
            "M{inset_left} {top}H{inset_right}A{r} {r} 0 0 1 {right} {inset_top}V{inset_bottom}A{r} {r} 0 0 1 {inset_right} {bottom}H{inset_left}A{r} {r} 0 0 1 {left} {inset_bottom}V{inset_top}A{r} {r} 0 0 1 {inset_left} {top}Z",
            left = fmt(left),
            right = fmt(right),
            top = fmt(top),
            bottom = fmt(bottom),
            inset_left = fmt(left + radius),
            inset_right = fmt(right - radius),
            inset_top = fmt(top + radius),
            inset_bottom = fmt(bottom - radius),
            r = fmt(radius),
        );
    }
    let mut points = vec![(left + radius, top), (right - radius, top)];

    let mut append_arc = |cx: f64, cy: f64, start: f64, end: f64| {
        for step in 1..=6 {
            let t = step as f64 / 6.0;
            let angle = start + (end - start) * t;
            points.push((cx + radius * angle.cos(), cy + radius * angle.sin()));
        }
    };

    append_arc(
        right - radius,
        top + radius,
        -std::f64::consts::FRAC_PI_2,
        0.0,
    );
    append_arc(
        right - radius,
        bottom - radius,
        0.0,
        std::f64::consts::FRAC_PI_2,
    );
    append_arc(
        left + radius,
        bottom - radius,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
    );
    append_arc(
        left + radius,
        top + radius,
        std::f64::consts::PI,
        std::f64::consts::PI * 1.5,
    );

    closed_path_d_from_points(&points)
}

#[cfg(feature = "rough-svg")]
struct C4RoughStroke<'a, 'work> {
    work: &'a OperationWorkMeter,
    randomness: &'a RoughRandomness,
    viewport: Option<&'a mut ViewportSolver<'work>>,
    origin: [f64; 2],
    width: f64,
}

#[cfg(feature = "rough-svg")]
impl C4RoughStroke<'_, '_> {
    fn prepare(&mut self, path_data: &str, offset: [f64; 2]) -> Result<String> {
        use merman_render_core::rough_svg::{
            ops_to_compact_svg_path_d, ops_to_svg_path_d, paths::compact_rough_path_bounds,
        };

        let operations = roughjs_prepare_hand_drawn_stroke_path_for_svg_path(
            RoughGeometryTarget::Svg,
            path_data,
            C4_HAND_DRAWN_ROUGHNESS,
            self.work,
            self.randomness,
        );
        self.work.checkpoint(OperationPhase::Emit)?;
        let operations = operations.ok_or_else(|| Error::InvalidModel {
            message: "c4: failed to generate handDrawn stroke geometry".to_string(),
        })?;
        if let Some(viewport) = &mut self.viewport {
            self.work.charge_emit_work(operations.ops.len())?;
            if let Some(bounds) = compact_rough_path_bounds(&operations) {
                let [x, y] = [0, 1]
                    .map(|i| canonicalize_number(self.origin[i]) + canonicalize_number(offset[i]));
                viewport.include(
                    Bounds {
                        min_x: bounds.min_x + x,
                        min_y: bounds.min_y + y,
                        max_x: bounds.max_x + x,
                        max_y: bounds.max_y + y,
                    },
                    canonicalize_number(self.width) / 2.0,
                )?;
            }
            Ok(ops_to_compact_svg_path_d(&operations))
        } else {
            Ok(ops_to_svg_path_d(&operations))
        }
    }
}

#[cfg(feature = "rough-svg")]
#[derive(Clone, Copy)]
struct C4ShapePaint<'a> {
    fill: &'a str,
    stroke: &'a str,
    stroke_width: f64,
    dash: &'static str,
}

#[cfg(feature = "rough-svg")]
fn c4_write_hand_drawn_shape(
    out: &mut impl SvgOutput,
    silhouette: &str,
    paint: C4ShapePaint<'_>,
    rough: &mut C4RoughStroke<'_, '_>,
    offset: [f64; 2],
) -> Result<()> {
    let outline = rough.prepare(silhouette, offset)?;
    let C4ShapePaint {
        fill,
        stroke,
        stroke_width,
        dash,
    } = paint;
    let _ = write!(
        out,
        r#"<path class="rough-fill" d="{}" fill="{}" stroke="none"/><path class="rough-stroke" d="{}" stroke="{}" stroke-width="{}" fill="none"{dash} style="stroke-width:{}px !important"/>"#,
        escape_attr(silhouette),
        escape_attr(fill),
        escape_attr(&outline),
        escape_attr(stroke),
        fmt(stroke_width),
        fmt(stroke_width),
    );
    out.checkpoint()
}

#[allow(
    clippy::too_many_arguments,
    reason = "The SVG writer takes geometry, resolved styles, and drawing context separately."
)]
fn c4_write_unified_shape(
    out: &mut impl SvgOutput,
    shape: &C4ShapeLayout,
    node_shape: C4NodeShape,
    fill: &str,
    stroke: &str,
    #[cfg(feature = "rough-svg")] look: C4Look,
    #[cfg(feature = "rough-svg")] work_meter: &OperationWorkMeter,
    #[cfg(feature = "rough-svg")] randomness: &RoughRandomness,
    native: Option<&C4NativeStyle>,
    compact: bool,
    #[cfg(feature = "rough-svg")] viewport: Option<&mut ViewportSolver<'_>>,
) -> Result<()> {
    let width = shape.width.max(1.0);
    let height = shape.height.max(1.0);
    let radius = native.map_or(C4_ROUNDED_RADIUS, |theme| theme.radius);
    #[cfg(feature = "rough-svg")]
    let stroke_width = native.map_or(2.0, |theme| theme.shape_width);
    let dash = if (compact || native.is_some()) && c4_is_external(&shape.type_c4_shape) {
        r#" stroke-dasharray="4 3""#
    } else {
        ""
    };

    #[cfg(feature = "rough-svg")]
    if look.is_hand_drawn() {
        let mut rough = C4RoughStroke {
            work: work_meter,
            randomness,
            viewport,
            origin: [shape.x + shape.width / 2.0, shape.y + shape.height / 2.0],
            width: stroke_width,
        };
        let paint = C4ShapePaint {
            fill,
            stroke,
            stroke_width,
            dash: if dash.is_empty() {
                r#" stroke-dasharray="0 0""#
            } else {
                dash
            },
        };
        match node_shape {
            C4NodeShape::Rounded => {
                let path = c4_rounded_rect_path_d(width, height, radius, compact);
                out.push_str(r#"<g class="basic label-container">"#);
                out.checkpoint()?;
                c4_write_hand_drawn_shape(out, &path, paint, &mut rough, [0.0; 2])?;
                out.push_str("</g>");
                return out.checkpoint();
            }
            C4NodeShape::Framed => {
                let path = c4_rounded_rect_path_d(width, height, radius, compact);
                out.push_str(r#"<g class="basic label-container">"#);
                out.checkpoint()?;
                c4_write_hand_drawn_shape(out, &path, paint, &mut rough, [0.0; 2])?;
                let frame_x = width / 2.0 - C4_FRAMED_FRAME_WIDTH;
                let frame_path = format!(
                    "M{} {} L{} {} M{} {} L{} {}",
                    fmt(-frame_x),
                    fmt(-height / 2.0),
                    fmt(-frame_x),
                    fmt(height / 2.0),
                    fmt(frame_x),
                    fmt(-height / 2.0),
                    fmt(frame_x),
                    fmt(height / 2.0),
                );
                let frame_d = rough.prepare(&frame_path, [0.0; 2])?;
                let _ = write!(
                    out,
                    r#"<path class="rough-frame" d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="0 0" style="stroke-width:{}px !important"/>"#,
                    escape_attr(&frame_d),
                    escape_attr(stroke),
                    fmt(stroke_width),
                    fmt(stroke_width),
                );
                out.checkpoint()?;
                out.push_str("</g>");
                return out.checkpoint();
            }
            C4NodeShape::Person => {
                let C4PersonOutline {
                    head_radius,
                    head_y,
                    body_height,
                    body_radius,
                    body_top,
                } = C4PersonOutline::new(width, height);
                // The path helper is centered, so translate the body into the person silhouette
                // after generation instead of baking the offset into the shape's layout box.
                let body_path = c4_rounded_rect_path_d(width, body_height, body_radius, compact);
                let head_path = format!(
                    "M{r},0 A{r},{r} 0,0,1 {left},0 A{r},{r} 0,0,1 {r},0 Z",
                    r = fmt(head_radius),
                    left = fmt(-head_radius),
                );
                out.push_str(r#"<g class="basic label-container">"#);
                out.checkpoint()?;
                let _ = write!(
                    out,
                    r#"<g transform="translate(0,{})">"#,
                    fmt(body_top + body_height / 2.0)
                );
                out.checkpoint()?;
                c4_write_hand_drawn_shape(
                    out,
                    &body_path,
                    paint,
                    &mut rough,
                    [0.0, body_top + body_height / 2.0],
                )?;
                out.push_str("</g>");
                let _ = write!(out, r#"<g transform="translate(0,{})">"#, fmt(head_y));
                out.checkpoint()?;
                c4_write_hand_drawn_shape(out, &head_path, paint, &mut rough, [0.0, head_y])?;
                out.push_str("</g></g>");
                return out.checkpoint();
            }
            C4NodeShape::Cylinder => {
                let rx = width / 2.0;
                let ry = c4_cap_radius(width);
                let body_height = (height - 2.0 * ry).max(1.0);
                // Fill the closed silhouette before painting the open interior rim.
                let body_path = format!(
                    "M0,{ry} a{rx},{ry} 0,0,1 {w},0 v{h} a{rx},{ry} 0,0,1 {mw},0 Z",
                    ry = fmt(ry),
                    rx = fmt(rx),
                    w = fmt(width),
                    h = fmt(body_height),
                    mw = fmt(-width),
                );
                let rim_path = format!(
                    "M0,{ry} a{rx},{ry} 0,0,0 {w},0",
                    ry = fmt(ry),
                    rx = fmt(rx),
                    w = fmt(width),
                );
                out.push_str(r#"<g class="basic label-container" transform="translate("#);
                let _ = write!(
                    out,
                    "{}, {})\">",
                    fmt(-width / 2.0),
                    fmt(-(body_height / 2.0 + ry))
                );
                out.checkpoint()?;
                let offset = [-width / 2.0, -(body_height / 2.0 + ry)];
                c4_write_hand_drawn_shape(out, &body_path, paint, &mut rough, offset)?;
                let rim = rough.prepare(&rim_path, offset)?;
                let _ = write!(
                    out,
                    r#"<path class="rough-stroke" d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="0 0" style="fill:none !important;stroke:{} !important;stroke-width:{}px !important"/>"#,
                    escape_attr(&rim),
                    escape_attr(stroke),
                    fmt(stroke_width),
                    escape_attr(stroke),
                    fmt(stroke_width),
                );
                out.push_str("</g>");
                return out.checkpoint();
            }
            C4NodeShape::HorizontalCylinder => {
                let h = height.max(1.0);
                let ry = h / 2.0;
                let rx = c4_cap_radius(h);
                let body_path = format!(
                    "M0,0 a{rx},{ry} 0,0,1 0,{mh} h{w} a{rx},{ry} 0,0,1 0,{h} Z",
                    rx = fmt(rx),
                    ry = fmt(ry),
                    mh = fmt(-h),
                    w = fmt(width),
                    h = fmt(h),
                );
                let rim_path = format!(
                    "M{w},{mh} a{rx},{ry} 0,0,0 0,{h}",
                    w = fmt(width),
                    mh = fmt(-h),
                    rx = fmt(rx),
                    ry = fmt(ry),
                    h = fmt(h),
                );
                out.push_str(r#"<g class="basic label-container" transform="translate("#);
                let _ = write!(out, "{}, {})\">", fmt(-width / 2.0), fmt(h / 2.0));
                out.checkpoint()?;
                let offset = [-width / 2.0, h / 2.0];
                c4_write_hand_drawn_shape(out, &body_path, paint, &mut rough, offset)?;
                let rim = rough.prepare(&rim_path, offset)?;
                let _ = write!(
                    out,
                    r#"<path class="rough-stroke" d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="0 0" style="fill:none !important;stroke:{} !important;stroke-width:{}px !important"/>"#,
                    escape_attr(&rim),
                    escape_attr(stroke),
                    fmt(stroke_width),
                    escape_attr(stroke),
                    fmt(stroke_width),
                );
                out.push_str("</g>");
                return out.checkpoint();
            }
        }
    }

    let shape_style = |with_radius: bool| {
        if with_radius {
            format!(
                "fill:{} !important;stroke:{} !important;rx:{radius}px !important;ry:{radius}px !important",
                fill,
                stroke,
                radius = fmt(radius),
            )
        } else {
            format!("fill:{} !important;stroke:{} !important", fill, stroke)
        }
    };
    match node_shape {
        C4NodeShape::Rounded => {
            let radius_attr = native.map_or(5.0, |theme| theme.radius);
            let _ = write!(
                out,
                r#"<rect class="basic label-container" style="{}" rx="{radius}" ry="{radius}" x="{}" y="{}" width="{}" height="{}"{dash}/>"#,
                escape_attr(&shape_style(true)),
                fmt(-width / 2.0),
                fmt(-height / 2.0),
                fmt(width),
                fmt(height),
                radius = fmt(radius_attr),
            );
        }
        C4NodeShape::Framed => {
            let frame_width = C4_FRAMED_FRAME_WIDTH;
            let points = format!(
                "0,0 {},0 {},-{} 0,-{} 0,0 -8,0 {},0 {},-{} -8,-{} -8,0",
                fmt(width - 2.0 * frame_width),
                fmt(width - 2.0 * frame_width),
                fmt(height),
                fmt(height),
                fmt(width - frame_width),
                fmt(width - frame_width),
                fmt(height),
                fmt(height),
            );
            let _ = write!(
                out,
                r#"<polygon points="{}" class="label-container" transform="translate({}, {})" style="{}"{dash}/>"#,
                points,
                fmt(-width / 2.0),
                fmt(height / 2.0),
                // The C4 adapter supplies the same rx/ry node overrides for rounded and
                // framed elements; preserve those inline styles even though SVG polygons ignore
                // the radius properties.
                escape_attr(&shape_style(true)),
            );
        }
        C4NodeShape::Person => {
            let C4PersonOutline {
                head_radius,
                head_y,
                body_height,
                body_radius,
                body_top,
            } = C4PersonOutline::new(width, height);
            let _ = write!(
                out,
                r#"<g class="basic label-container"><rect x="{}" y="{}" width="{}" height="{}" rx="{}" ry="{}" style="{}"{dash}/><circle cx="0" cy="{}" r="{}" style="{}"{dash}/></g>"#,
                fmt(-width / 2.0),
                fmt(body_top),
                fmt(width),
                fmt(body_height),
                fmt(body_radius),
                fmt(body_radius),
                escape_attr(&shape_style(false)),
                fmt(head_y),
                fmt(head_radius),
                escape_attr(&shape_style(false))
            );
        }
        C4NodeShape::Cylinder => {
            let rx = width / 2.0;
            let ry = c4_cap_radius(width);
            let body_height = (height - 2.0 * ry).max(1.0);
            let path = format!(
                "M0,{}a{},{} 0,0,0 {},0a{},{} 0,0,0 {},0l0,{}a{},{} 0,0,0 {},0l0,{}",
                fmt(ry),
                fmt(rx),
                fmt(ry),
                fmt(width),
                fmt(rx),
                fmt(ry),
                fmt(-width),
                fmt(body_height),
                fmt(rx),
                fmt(ry),
                fmt(width),
                fmt(-body_height)
            );
            let _ = write!(
                out,
                r#"<path class="basic label-container outer-path" d="{}" transform="translate({}, {})" style="{}"{dash}/>"#,
                escape_attr(&path),
                fmt(-width / 2.0),
                fmt(-(body_height / 2.0 + ry)),
                escape_attr(&shape_style(false))
            );
        }
        C4NodeShape::HorizontalCylinder => {
            let h = height.max(1.0);
            let ry = h / 2.0;
            let rx = c4_cap_radius(h);
            let path = format!(
                "M0,0\n    a{},{} 0,0,1 0,-{}\n    l{},0\n    a{},{} 0,0,1 0,{}\n    M{},-{}\n    a{},{} 0,0,0 0,{}\n    l-{},0",
                fmt(rx),
                fmt(ry),
                fmt(h),
                fmt(width),
                fmt(rx),
                fmt(ry),
                fmt(h),
                fmt(width),
                fmt(h),
                fmt(rx),
                fmt(ry),
                fmt(h),
                fmt(width)
            );
            let _ = write!(
                out,
                r#"<path class="basic label-container outer-path" d="{}" transform="translate({}, {})" style="{}"{dash}/>"#,
                escape_attr(&path),
                fmt(-width / 2.0),
                fmt(h / 2.0),
                escape_attr(&shape_style(false))
            );
        }
    }
    out.checkpoint()
}

#[cfg(feature = "layout-shoal")]
pub(super) struct C4ShoalSvgContext<'a> {
    pub(super) routes: &'a C4RoutedGeometry,
    pub(super) shafts: Option<&'a [C4PaintedShaft]>,
    pub(super) viewport_padding: Option<[f64; 2]>,
    pub(super) text_measurer: &'a dyn TextMeasurer,
    pub(super) rough_centerlines: &'a [Option<String>],
}

/// The projected SVG identity, root policy, and resources of the current operation.
pub struct C4SvgContext<'a> {
    diagram_id: SvgId<'a>,
    pub(super) viewport: RootViewportContext<'a>,
    pub(super) canvas_background: Option<Color>,
    pub(super) work_meter: &'a OperationWorkMeter,
    #[cfg(feature = "rough-svg")]
    operation: &'a OperationContext,
    pub(super) legacy_boundary_measurer: Option<&'a dyn TextMeasurer>,
    #[cfg(feature = "layout-shoal")]
    pub(super) shoal: Option<C4ShoalSvgContext<'a>>,
}

impl<'a> C4SvgContext<'a> {
    pub fn new(
        diagram_id: SvgId<'a>,
        viewport: RootViewportContext<'a>,
        canvas_background: Option<Color>,
        work_meter: &'a OperationWorkMeter,
        operation: &'a OperationContext,
    ) -> Self {
        #[cfg(not(feature = "rough-svg"))]
        let _ = operation;
        Self {
            diagram_id,
            viewport,
            canvas_background,
            work_meter,
            #[cfg(feature = "rough-svg")]
            operation,
            legacy_boundary_measurer: None,
            #[cfg(feature = "layout-shoal")]
            shoal: None,
        }
    }

    pub fn with_legacy_boundary_measurer(mut self, text_measurer: &'a dyn TextMeasurer) -> Self {
        self.legacy_boundary_measurer = Some(text_measurer);
        self
    }

    #[cfg(all(feature = "layout-shoal", feature = "native-compact"))]
    pub(super) fn has_shoal_routes(&self) -> bool {
        self.shoal.is_some()
    }

    /// Supplies routed C4 geometry. A plain `&C4RoutedGeometry` uses the SVG path data.
    #[cfg(feature = "layout-shoal")]
    pub fn with_shoal(
        mut self,
        routes: impl Into<C4ShoalSvgRoutes<'a>>,
        text_measurer: &'a dyn TextMeasurer,
    ) -> Self {
        let C4ShoalSvgRoutes {
            routes,
            shafts,
            viewport_padding,
            canvas_background,
        } = routes.into();
        self.canvas_background = canvas_background.or(self.canvas_background);
        self.shoal = Some(C4ShoalSvgContext {
            routes,
            shafts,
            viewport_padding,
            text_measurer,
            rough_centerlines: &[],
        });
        self
    }

    #[cfg(feature = "layout-shoal")]
    #[doc(hidden)]
    pub fn with_rough_centerlines(mut self, centerlines: &'a [Option<String>]) -> Self {
        if let Some(shoal) = &mut self.shoal {
            shoal.rough_centerlines = centerlines;
        }
        self
    }
}

pub(super) fn c4_title<'a>(
    layout: &'a C4DiagramLayout,
    model: &'a C4DiagramModel,
    diagram_title: Option<&'a str>,
) -> Option<&'a str> {
    diagram_title
        .or(layout.title.as_deref())
        .or(model.title.as_deref())
        .map(str::trim)
        .filter(|title| !title.is_empty())
}

pub(super) fn c4_layout_bounds(layout: &C4DiagramLayout, [x, y]: [f64; 2]) -> Bounds {
    layout.bounds.clone().unwrap_or(Bounds {
        min_x: x,
        min_y: y,
        max_x: x + layout.width.max(1.0),
        max_y: y + layout.height.max(1.0),
    })
}

pub(super) fn c4_initial_viewport(
    bounds: &Bounds,
    [mx, my]: [f64; 2],
    compatibility_title: bool,
    use_bounds_min_y: bool,
    clip_outset: f64,
) -> (root_svg::DiagramBounds, [f64; 2]) {
    let box_width = (bounds.max_x - bounds.min_x).max(1.0);
    let box_height = (bounds.max_y - bounds.min_y).max(1.0);
    let width = (box_width + 2.0 * mx).max(1.0);
    let height = (box_height + 2.0 * my).max(1.0);
    let extra_height = if compatibility_title { 60.0 } else { 0.0 };
    let y = if use_bounds_min_y {
        bounds.min_y - (my + extra_height)
    } else {
        -(my + extra_height)
    };
    (
        root_svg::DiagramBounds::from_view_box(
            bounds.min_x - mx - clip_outset,
            y - clip_outset,
            width + 2.0 * clip_outset,
            height + extra_height + 2.0 * clip_outset,
        ),
        [(width - 2.0 * mx) / 2.0 - 4.0 * mx, bounds.min_y + my],
    )
}

pub(super) fn c4_include_title_plate(
    root: &mut root_svg::DiagramBounds,
    plate: Box2D<f64>,
    painted: Option<&mut ViewportSolver<'_>>,
) -> Result<()> {
    if let Some(viewport) = painted {
        viewport.include(
            Bounds {
                min_x: plate.min.x,
                min_y: plate.min.y,
                max_x: plate.max.x,
                max_y: plate.max.y,
            },
            0.0,
        )?;
    }
    let viewport = Box2D::new(
        Point2D::new(root.min_x, root.min_y),
        Point2D::new(root.min_x + root.width, root.min_y + root.height),
    );
    if !viewport.contains_box(&plate) {
        let merged = viewport.union(&plate);
        *root = root_svg::DiagramBounds::from_view_box(
            merged.min.x,
            merged.min.y,
            merged.width(),
            merged.height(),
        );
    }
    Ok(())
}

pub(super) fn c4_root_spec(
    mut root: root_svg::DiagramBounds,
    painted: Option<ViewportSolver<'_>>,
    [mx, my]: [f64; 2],
    use_max_width: bool,
) -> root_svg::RootViewportSpec {
    if let Some(bounds) = painted.and_then(ViewportSolver::into_bounds) {
        let [left, top, right, bottom] = [
            root.min_x.min(bounds.min_x - mx),
            root.min_y.min(bounds.min_y - my),
            (root.min_x + root.width).max(bounds.max_x + mx),
            (root.min_y + root.height).max(bounds.max_y + my),
        ];
        root = root_svg::DiagramBounds::from_view_box(left, top, right - left, bottom - top);
    }
    root_svg::RootViewportSpec::mermaid(root, use_max_width)
        .with_max_width(root_svg::RootMaxWidth::SvgNumber(root.width))
}

/// Renders C4 with its prepared layout and terminal paint.
pub fn render_c4_diagram_svg_typed(
    artifact: &C4PreparedArtifact,
    model: &C4DiagramModel,
    effective_config: &serde_json::Value,
    diagram_title: Option<&str>,
    context: C4SvgContext<'_>,
) -> Result<root_svg::RootedSvg> {
    let layout = artifact.layout();
    let C4PreparedArtifact {
        typography_theme,
        cluster_theme,
        text_paint,
        ..
    } = artifact;
    let diagram_id = context.diagram_id;
    let native = typography_theme.native_style();
    #[cfg(feature = "layout-shoal")]
    let shoal = context.shoal.as_ref();
    #[cfg(feature = "layout-shoal")]
    let is_shoal = shoal.is_some();
    #[cfg(not(feature = "layout-shoal"))]
    let is_shoal = false;

    let c4_cfg = C4ConfigView::new(effective_config);
    let look = c4_cfg.look();
    merman_render_core::require_rough_svg(
        "c4",
        look.is_hand_drawn() || native.is_some_and(|style| style.edge_style == EdgeStyle::Sketch),
    )?;
    let canvas = cluster_theme.resolve_canvas_background(context.canvas_background);
    let soften_boundary_surfaces =
        native.is_some() && canvas.is_some_and(|color| color.channels()[3] == 0);
    let [diagram_margin_x, diagram_margin_y] = {
        let padding = [c4_cfg.diagram_margin_x(), c4_cfg.diagram_margin_y()];
        #[cfg(feature = "layout-shoal")]
        let padding = shoal.and_then(|s| s.viewport_padding).unwrap_or(padding);
        padding
    };
    let use_max_width = layout.use_max_width;
    let look_defs = PreparedLookDefs::new(effective_config);
    let has_gradient = look_defs.uses_gradient();
    let emit_shadow_defs = typography_theme
        .common_css()
        .references_builtin_drop_shadow()
        || (is_shoal && look.is_neo());

    let margins = [diagram_margin_x, diagram_margin_y];
    let bounds = c4_layout_bounds(layout, margins);
    let title = c4_title(layout, model, diagram_title);
    let title_measurer = context.legacy_boundary_measurer;
    #[cfg(feature = "layout-shoal")]
    let title_measurer = shoal.map(|shoal| shoal.text_measurer).or(title_measurer);
    let hand_drawn_outset = look.hand_drawn_outset();
    let measured_title = title
        .filter(|_| is_shoal || native.is_some())
        .map(|title| -> Result<_> {
            let style = typography_theme.title_text_style();
            let fallback = DeterministicTextMeasurer::default();
            let measurer = title_measurer.unwrap_or(&fallback);
            let max_width = context
                .viewport
                .fit_ink_width(diagram_margin_x + hand_drawn_outset);
            MeasuredTitle::prepare(title, &style, max_width, measurer, context.work_meter)
        })
        .transpose()?;
    let mut painted = (measured_title.is_some()
        || look.is_hand_drawn() && (is_shoal || native.is_some()))
    .then(|| ViewportSolver::new(context.work_meter));
    if let Some(viewport) = &mut painted {
        viewport.include(bounds.clone(), 0.0)?;
    }
    // Keep hand-drawn wobble inside caption-cutout clip frames even when final viewBox uses `painted`.
    let (mut root_bounds, legacy_title_at) = c4_initial_viewport(
        &bounds,
        margins,
        title.is_some() && measured_title.is_none(),
        is_shoal || measured_title.is_some(),
        hand_drawn_outset,
    );

    let aria_roledescription = "c4";

    let acc_descr = model.acc_descr.as_deref().filter(|s| !s.is_empty());
    let aria_describedby = acc_descr.map(|_| format!("chart-desc-{diagram_id}"));
    let aria_labelledby = model
        .acc_title
        .as_ref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|_| format!("chart-title-{diagram_id}"));
    let a11y_suffixes = [&aria_labelledby, &aria_describedby].map(|id| {
        id.as_deref()?
            .strip_prefix(diagram_id.semantic_str())?
            .strip_prefix('-')
    });
    let reserved = |alias: &str| {
        reserved_definition_id(alias, is_shoal || native.is_some(), is_shoal)
            || look_defs.defines_local_id(alias, emit_shadow_defs)
            || a11y_suffixes.contains(&Some(alias))
    };

    let mut out = BoundedSvgOutput::new(context.work_meter);
    let mut root_chrome = root_svg::RootChrome::new(diagram_id, aria_roledescription);
    root_chrome.aria_labelledby = aria_labelledby.as_deref();
    root_chrome.aria_describedby = aria_describedby.as_deref();
    root_chrome.dom.trailing_newline = false;
    let defer_viewport = soften_boundary_surfaces || painted.is_some();
    let mut root_document = if defer_viewport {
        context.viewport.begin_document(
            &mut out,
            root_svg::DeferredRootSpec::mermaid(use_max_width),
            root_chrome,
        )?
    } else {
        context.viewport.write_open(
            &mut out,
            c4_root_spec(root_bounds, None, margins, use_max_width),
            root_chrome,
        )?
    };
    context.work_meter.checkpoint(OperationPhase::Emit)?;

    if let Some(title) = model
        .acc_title
        .as_deref()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        let _ = write!(
            &mut out,
            r#"<title id="chart-title-{id}">{text}</title>"#,
            id = diagram_id,
            text = escape_xml(title)
        );
        out.checkpoint()?;
    }
    if let Some(descr) = acc_descr {
        let _ = write!(
            &mut out,
            r#"<desc id="chart-desc-{id}">{text}</desc>"#,
            id = diagram_id,
            text = escape_xml(descr)
        );
        out.checkpoint()?;
    }

    out.push_str("<style>");
    out.checkpoint()?;
    {
        let mut css_out = XmlTextOutput::new(&mut out);
        write_c4_css_with_typography(&mut css_out, diagram_id, typography_theme)?;
    }
    out.push_str("</style>");
    out.checkpoint()?;
    out.push_str("<g/>");
    out.checkpoint()?;
    if emit_shadow_defs {
        look_defs.write_shadow_defs(&mut out, diagram_id)?;
    }
    if has_gradient {
        out.push_str("<defs>");
        look_defs.write_gradient(&mut out, diagram_id)?;
        out.push_str("</defs>");
        out.checkpoint()?;
    }
    if !is_shoal || !look.is_hand_drawn() {
        write_c4_base_defs(&mut out, diagram_id)?;
    }

    context.work_meter.charge_emit_work(model.shapes.len())?;
    let mut shape_aliases = std::collections::HashMap::new();
    shape_aliases
        .try_reserve(model.shapes.len())
        .map_err(|_| Error::layout_allocation_failed("c4"))?;
    for (index, shape) in model.shapes.iter().enumerate() {
        context
            .work_meter
            .charge_emit_work(shape.alias.len().div_ceil(32))?;
        shape_aliases.entry(shape.alias.as_str()).or_insert(index);
    }
    #[cfg(feature = "rough-svg")]
    let hand_drawn_randomness = operation_randomness(
        context.operation,
        merman_render_core::config::HandDrawnSeedConfig::from_value(
            effective_config.get("handDrawnSeed"),
        )
        .resolve_or_zero(merman_render_core::config::HandDrawnSeedPolicy::JsonNumber),
        "render.c4.roughjs",
    );
    let canvas = canvas.or_else(|| native.is_none().then(|| classic_canvas(effective_config)));
    let tree = cluster_theme.tree();
    let mut boundary_backdrops = if is_shoal || native.is_some() {
        let count = layout.boundaries.len();
        context.work_meter.charge_emit_work(count)?;
        let mut backdrops = try_vec_with_capacity(count)?;
        backdrops.resize(count, canvas.unwrap_or(Color::TRANSPARENT));
        Some(backdrops)
    } else {
        None
    };
    let boundary_title_paint = |index, backdrop| {
        let theme_background = soften_boundary_surfaces
            .then(|| cluster_theme.boundary_theme_background(index))
            .flatten();
        text_paint.boundary_title_paint(index, backdrop, theme_background)
    };
    #[cfg(feature = "layout-shoal")]
    let mut relation_surfaces = (is_shoal && cluster_theme.has_authored_background())
        .then(|| relation_paint::BoundarySurfaces::new(canvas, context.work_meter));

    for item in c4_paint_order(tree, layout, context.work_meter)? {
        context.work_meter.checkpoint(OperationPhase::Emit)?;
        match item {
            C4PaintItem::BoundaryBackground(index) => {
                let boundary = &layout.boundaries[index];
                let background = cluster_theme.boundary_background(index, soften_boundary_surfaces);
                let parent = tree.parent(index);
                if let (Some(backdrops), Some(parent)) = (&mut boundary_backdrops, parent) {
                    let underlay = backdrops[parent];
                    backdrops[index] = background.as_ref().map_or(underlay, |background| {
                        literal_color(background.fill).map_or(Color::TRANSPARENT, |fill| {
                            fill.composite(underlay, background.opacity)
                        })
                    });
                }
                #[cfg(feature = "layout-shoal")]
                if let Some(surfaces) = &mut relation_surfaces {
                    surfaces.push(index, parent, boundary, background.as_ref())?;
                }
                let Some(background) = background else {
                    continue;
                };
                let _ = write!(
                    &mut out,
                    r#"<rect class="c4-boundary-background" x="{}" y="{}" fill="{}" stroke="none" width="{}" height="{}" rx="{radius}" ry="{radius}""#,
                    fmt(boundary.x),
                    fmt(boundary.y),
                    escape_attr(background.fill),
                    fmt(boundary.width),
                    fmt(boundary.height),
                    radius = escape_attr_display(background.radius),
                );
                if background.opacity < 1.0 {
                    let _ = write!(&mut out, r#" fill-opacity="{}""#, fmt(background.opacity));
                }
                out.push_str("/>");
                out.checkpoint()?;
            }
            C4PaintItem::Shape(index) => {
                let s = &layout.shapes[index];
                let meta = model.shapes.get(index);
                let paint = text_paint
                    .element_paint(index)
                    .ok_or_else(|| Error::InvalidModel {
                        message: format!("c4: missing prepared element paint {}", s.alias),
                    })?;
                let bg_color = paint.background.as_str();
                let border_color = paint.border.as_str();
                let font_color = paint.text.as_str();
                let Some(meta) = meta else {
                    return Err(Error::InvalidModel {
                        message: format!("c4: missing model shape {}", s.alias),
                    });
                };
                let node_shape = c4_node_shape(meta);
                let classes = c4_shape_classes(s.type_c4_shape.as_str());
                let duplicate = shape_aliases
                    .get(s.alias.as_str())
                    .is_some_and(|&first| first != index);
                let disambiguated = (reserved(&s.alias) || duplicate)
                    .then(|| {
                        available_local_svg_id(
                            format!("c4-node-{index}"),
                            shape_aliases.len().saturating_add(a11y_suffixes.len()),
                            |id| shape_aliases.contains_key(id) || reserved(id),
                            context.work_meter,
                        )
                    })
                    .transpose()?;
                let node_id = disambiguated.as_deref().unwrap_or(&s.alias);
                let _ = write!(
                    &mut out,
                    r#"<g transform="translate({}, {})"><g id="{}" class="node {}""#,
                    fmt(s.x + s.width / 2.0),
                    fmt(s.y + s.height / 2.0),
                    escape_attr_display(scoped_svg_id(diagram_id, node_id)),
                    escape_attr_display(&classes),
                );
                if look != C4Look::Classic {
                    let _ = write!(out, r#" data-look="{}""#, look.as_str());
                }
                if is_shoal || disambiguated.is_some() {
                    let _ = write!(
                        out,
                        r#" data-et="node" data-id="{}""#,
                        escape_attr(&s.alias)
                    );
                }
                out.push_str(">");
                out.checkpoint()?;

                #[cfg(feature = "rough-svg")]
                let randomness = if (is_shoal || native.is_some()) && look.is_hand_drawn() {
                    context.work_meter.charge_emit_work(s.alias.len())?;
                    Some(element_randomness(
                        &hand_drawn_randomness,
                        "c4.node",
                        &s.alias,
                    ))
                } else {
                    None
                };
                c4_write_unified_shape(
                    &mut out,
                    s,
                    node_shape,
                    bg_color,
                    border_color,
                    #[cfg(feature = "rough-svg")]
                    look,
                    #[cfg(feature = "rough-svg")]
                    context.work_meter,
                    #[cfg(feature = "rough-svg")]
                    randomness.as_ref().unwrap_or(&hand_drawn_randomness),
                    native,
                    is_shoal || native.is_some(),
                    #[cfg(feature = "rough-svg")]
                    painted.as_mut(),
                )?;

                let sections = c4_node_label_sections(s);
                let (total_width, [label_x, label_y]) =
                    c4_node_label_geometry(s, node_shape, c4_cfg.shape_padding(), &sections);
                let _ = write!(
                    &mut out,
                    r#"<g class="label" style="color:{} !important" transform="translate({}, {})"><rect/>"#,
                    escape_attr(font_color),
                    fmt(label_x),
                    fmt(label_y),
                );
                out.checkpoint()?;
                let mut section_y = 0.0;
                for (class, block) in ["c4-name", "c4-type", "c4-descr"].into_iter().zip(sections) {
                    if let Some(block) = block {
                        c4_write_unified_section(
                            &mut out,
                            class,
                            block,
                            total_width,
                            section_y,
                            font_color,
                        );
                        out.checkpoint()?;
                        section_y += block.height + 3.0;
                    }
                }
                out.push_str("</g></g></g>");
                out.checkpoint()?;
            }
            C4PaintItem::Boundary(index) => {
                let b = &layout.boundaries[index];
                let meta = model.boundaries.get(index);
                let backdrop = boundary_backdrops
                    .as_ref()
                    .map_or(Color::TRANSPARENT, |colors| colors[index]);
                let (font_color, title_background) = boundary_title_paint(index, backdrop)
                    .ok_or_else(|| Error::InvalidModel {
                        message: format!("c4: missing prepared boundary paint {}", b.alias),
                    })?;
                let is_node_type = meta.and_then(|m| m.node_type.as_deref()).is_some();
                let Some((fill_color, stroke_color, boundary_radius_attr)) =
                    cluster_theme.boundary_tokens(index)
                else {
                    return Err(Error::InvalidModel {
                        message: format!("C4 cluster theme plan is missing boundary `{}`", b.alias),
                    });
                };
                let terminal_fill = if cluster_theme.has_separate_background(index) {
                    "none"
                } else {
                    fill_color
                };

                if is_shoal {
                    let _ = write!(
                        out,
                        r#"<g data-et="cluster" data-id="{}">"#,
                        escape_attr(&b.alias)
                    );
                } else {
                    out.push_str("<g>");
                }
                out.checkpoint()?;
                let stroke_width = native.map_or(1.0, |theme| theme.shape_width);
                let dash = if !is_node_type {
                    r#" stroke-dasharray="7.0,7.0""#
                } else {
                    ""
                };
                if is_shoal && look.is_hand_drawn() {
                    #[cfg(feature = "rough-svg")]
                    {
                        let radius = boundary_radius_attr.parse().unwrap_or(2.5);
                        let silhouette = c4_rounded_rect_path_d(b.width, b.height, radius, true);
                        context.work_meter.charge_emit_work(b.alias.len())?;
                        let randomness =
                            element_randomness(&hand_drawn_randomness, "c4.boundary", &b.alias);
                        let mut rough = C4RoughStroke {
                            work: context.work_meter,
                            randomness: &randomness,
                            viewport: painted.as_mut(),
                            origin: [b.x + b.width / 2.0, b.y + b.height / 2.0],
                            width: stroke_width,
                        };
                        let outline = rough.prepare(&silhouette, [0.0; 2])?;
                        let _ = write!(
                            &mut out,
                            r#"<path class="c4-boundary-outline" transform="translate({}, {})" d="{}" fill="none" stroke="{}" stroke-width="{}"{dash}/>"#,
                            fmt(b.x + b.width / 2.0),
                            fmt(b.y + b.height / 2.0),
                            escape_attr(&outline),
                            escape_attr(stroke_color),
                            fmt(stroke_width),
                        );
                    }
                } else {
                    let _ = write!(
                        &mut out,
                        r#"<rect x="{}" y="{}" fill="{}" stroke="{}" width="{}" height="{}" rx="{}" ry="{}" stroke-width="{}"{dash}/>"#,
                        fmt(b.x),
                        fmt(b.y),
                        escape_attr(terminal_fill),
                        escape_attr(stroke_color),
                        fmt(b.width),
                        fmt(b.height),
                        escape_attr_display(boundary_radius_attr),
                        escape_attr_display(boundary_radius_attr),
                        fmt(stroke_width),
                    );
                }
                out.checkpoint()?;
                if is_shoal {
                    out.push_str(r#"<g class="cluster-label">"#);
                    out.checkpoint()?;
                }
                #[cfg(feature = "layout-shoal")]
                let title_ink = shoal
                    .and_then(|shoal| shoal.routes.boundary_titles.get(index)?.as_ref())
                    .map(|title| {
                        let ink = title.bounds;
                        Box2D::new(Point2D::new(ink.x0, ink.y0), Point2D::new(ink.x1, ink.y1))
                    });
                #[cfg(not(feature = "layout-shoal"))]
                let title_ink: Option<Box2D<f64>> = None;
                let title_left =
                    title_ink.map_or(b.x, |ink| 0.5 * (ink.min.x + ink.max.x) - b.width / 2.0);
                let sections = c4_boundary_sections(b, typography_theme);
                if let Some(fill) = title_background
                    && let Some(plate) = if let Some(ink) = title_ink {
                        Some(ink)
                    } else {
                        c4_boundary_title_background_bounds(
                            &sections,
                            Point2D::new(title_left + b.width / 2.0, b.y),
                            &context,
                        )?
                    }
                {
                    c4_include_title_plate(&mut root_bounds, plate, painted.as_mut())?;
                    let _ = write!(
                        &mut out,
                        r#"<rect class="c4-boundary-title-background" x="{}" y="{}" width="{}" height="{}" rx="4" fill="{fill}" stroke="none"/>"#,
                        fmt(plate.min.x),
                        fmt(plate.min.y),
                        fmt(plate.width()),
                        fmt(plate.height()),
                    );
                    out.checkpoint()?;
                }
                for (block, font, default_weight) in sections {
                    let Some(block) = block else { continue };
                    c4_write_text_by_tspan(
                        &mut out,
                        C4TspanText {
                            content: &block.text,
                            line_count: block.line_count,
                            x: title_left,
                            y: b.y + block.y,
                            width: b.width,
                            font_family: &font.css_font_family,
                            font_size: font.css_font_size_px.expect("C4 boundary font size"),
                            font_weight: font
                                .measurement_style
                                .font_weight
                                .as_deref()
                                .unwrap_or(default_weight),
                            attrs: &[("fill", font_color)],
                            shoal: is_shoal,
                            row_widths: block.boundary_row_widths(),
                        },
                    )?;
                }

                if is_shoal {
                    out.push_str("</g>");
                }
                out.push_str("</g>");
                out.checkpoint()?;
            }
        }
    }
    let classic_shoal = is_shoal && native.is_none();
    let relationship_line = text_paint.relationship_line();
    #[cfg(feature = "layout-shoal")]
    let transparent_native = native.filter(|_| is_shoal && soften_boundary_surfaces);
    #[cfg(feature = "layout-shoal")]
    let relation_background = transparent_native
        .filter(|theme| theme.edge_label_bg == EdgeLabelBackground::Auto)
        .map(|theme| theme.container_background);
    #[cfg(feature = "layout-shoal")]
    let relation_outline = transparent_native.and_then(|theme| {
        let stroke = Color::parse(relationship_line).ok()?;
        (stroke.channels()[3] == 255).then(|| {
            super::theme::readable_opaque_background(theme.container_background, Some(stroke))
        })
    });
    #[cfg(feature = "layout-shoal")]
    let caption_index = shoal
        .map(|geometry| {
            let boxes = layout
                .rels
                .iter()
                .zip(&geometry.routes.relations)
                .enumerate()
                .filter_map(|(idx, (relation, route))| {
                    let (ink, _) = text_paint.relation_paint(idx)?;
                    routed::caption_box(relation, route, relation_background.is_some(), ink)
                });
            // A title with no clear seat gets the same shaft-only knockout as a caption.
            // The cutout writer preserves the marker paint separately when it overlaps a hole.
            let titles = geometry
                .routes
                .boundary_titles
                .iter()
                .enumerate()
                .filter_map(|(i, title)| {
                    let title = title.as_ref().filter(|title| title.struck)?;
                    let backdrop = boundary_backdrops
                        .as_ref()
                        .map_or(Color::TRANSPARENT, |colors| colors[i]);
                    let (ink, _) = boundary_title_paint(i, backdrop)?;
                    (!is_transparent_paint(ink)).then_some(title.bounds)
                });
            let holes = boxes.chain(titles);
            CaptionCutouts::new(holes, context.work_meter)
        })
        .transpose()?;
    let canonical_marker = native.and_then(C4NativeStyle::relation_marker);
    if canonical_marker.is_none() {
        write_c4_relation_defs(
            &mut out,
            diagram_id,
            classic_shoal.then_some(relationship_line),
            native.map(|_| relationship_line),
        )?;
    }

    out.push_str("<g>");
    out.checkpoint()?;
    #[cfg(feature = "layout-shoal")]
    let mut relation_points = Vec::new();
    #[cfg(feature = "layout-shoal")]
    let outline_width = native.map_or(
        CLASSIC_SHAFT_OUTLINE_WIDTH,
        C4NativeStyle::routed_shaft_outline_width,
    );
    #[cfg(feature = "layout-shoal")]
    let marker_casing = canonical_marker.and_then(|marker| marker.casing(outline_width));
    #[cfg(feature = "layout-shoal")]
    let marker_reach = marker_casing.map_or(12.0, |casing| {
        let marker = casing.routing();
        marker.depth.hypot(marker.width / 2.0)
    });
    for (idx, rel) in layout.rels.iter().enumerate() {
        let (text_color, stroke_color) =
            text_paint
                .relation_paint(idx)
                .ok_or_else(|| Error::InvalidModel {
                    message: format!(
                        "c4: missing prepared relation paint {} -> {}",
                        rel.from, rel.to
                    ),
                })?;
        #[cfg(feature = "layout-shoal")]
        let outline = relation_outline.filter(|_| text_paint.uses_default_line(idx));
        #[cfg(not(feature = "layout-shoal"))]
        let outline = None;
        let shaft_ink = RelationInk {
            color: stroke_color,
            outline,
        };
        let marker_inks = [shaft_ink; 2];
        let connector_width = native.map_or(1.0, |theme| theme.connector_width);
        let (marker_start, marker_end) = c4_relation_markers(&rel.rel_type);

        #[cfg(feature = "layout-shoal")]
        let canonical = shoal
            .map(|shoal| {
                shoal
                    .routes
                    .relations
                    .get(idx)
                    .ok_or_else(|| Error::InvalidModel {
                        message: format!("c4: missing canonical relation {idx}"),
                    })
            })
            .transpose()?;
        #[cfg(feature = "layout-shoal")]
        let surfaces = relation_surfaces.as_ref().zip(canonical);
        #[cfg(feature = "layout-shoal")]
        let samples_shaft = surfaces.is_some() && text_paint.uses_default_line(idx);
        #[cfg(feature = "layout-shoal")]
        let shaft_geometry = shoal
            .zip(canonical)
            .filter(|_| {
                samples_shaft
                    || caption_index
                        .as_ref()
                        .is_some_and(|index| !index.is_empty())
            })
            .map(|(shoal, route)| {
                let Some(shafts) = shoal.shafts else {
                    return routed::ShaftGeometry::from_svg(&route.path, context.work_meter);
                };
                let shaft = shafts.get(idx).ok_or_else(|| Error::InvalidModel {
                    message: format!("c4: missing painted shaft {idx}"),
                })?;
                Ok(routed::ShaftGeometry::Recorded(shaft))
            })
            .transpose()?;
        #[cfg(feature = "layout-shoal")]
        let (shaft_ink, marker_inks) = match surfaces.zip(shaft_geometry.as_ref()) {
            Some(((surfaces, _), geometry)) if samples_shaft => surfaces.shaft_and_markers(
                geometry,
                shaft_ink,
                outline_width / 2.0,
                [marker_start, marker_end],
                marker_casing,
            )?,
            _ => (shaft_ink, marker_inks),
        };
        #[cfg(feature = "layout-shoal")]
        let (label_ink, local_background) = {
            let ink = RelationInk {
                color: text_color,
                outline: None,
            };
            match surfaces {
                Some((surfaces, route)) if text_paint.uses_default_text(idx) => {
                    surfaces.caption(route, ink, relation_background)?
                }
                _ => (ink, relation_background),
            }
        };
        #[cfg(feature = "layout-shoal")]
        let text_color = label_ink.color;
        let stroke_color = shaft_ink.color;
        let custom_classic_markers = classic_shoal
            && marker_inks
                .iter()
                .any(|ink| ink.color != relationship_line || ink.outline.is_some());
        let indexed = (native.is_some() || custom_classic_markers)
            .then(|| [format!("arrowhead-{idx}"), format!("arrowend-{idx}")]);
        let [arrowhead, arrowend] = indexed.as_ref().map_or(["arrowhead", "arrowend"], |ids| {
            ids.each_ref().map(String::as_str)
        });
        let markers = [
            marker_start.then_some(arrowend),
            marker_end.then_some(arrowhead),
        ];
        if let Some(glyph) = canonical_marker {
            out.push_str("<defs>");
            for (id, ink) in markers.into_iter().zip(marker_inks) {
                let Some(id) = id else { continue };
                let id = scoped_svg_id(diagram_id, id);
                #[cfg(feature = "layout-shoal")]
                if let Some((casing, outline)) = marker_casing.zip(ink.outline) {
                    casing.write_definition(&mut out, id, ink.color, &outline.to_string())?;
                    continue;
                }
                glyph.write_definition(&mut out, id, ink.color)?;
            }
            out.push_str("</defs>");
        } else if native.is_some() || marker_inks.iter().any(|ink| ink.outline.is_some()) {
            write_classic_c4_relation_arrows_with_ink(
                &mut out,
                diagram_id,
                [arrowhead, arrowend],
                marker_inks,
                is_shoal,
            )?;
        } else if custom_classic_markers {
            write_c4_relation_arrows(
                &mut out,
                diagram_id,
                [arrowhead, arrowend],
                marker_inks.map(|ink| Some(ink.color)),
            )?;
        }
        // Mermaid's compatibility layer appends relation shafts and text directly.
        let metadata_end = if (is_shoal || native.is_some())
            && let Some(source) = model.rels.get(idx)
        {
            let nav_security =
                merman_render_core::config::ResolvedRootConfig::from_config(effective_config)
                    .navigation_security();
            open_relation_metadata(&mut out, source, nav_security)?
        } else {
            ""
        };

        #[cfg(feature = "layout-shoal")]
        if let Some((route, captions)) = canonical.zip(caption_index.as_ref()) {
            routed::write_shaft(
                &mut out,
                (route, shaft_geometry.as_ref()),
                routed::ShaftPaint {
                    stroke: stroke_color,
                    width: connector_width,
                    outline: shaft_ink.outline.map(|outline| (outline, outline_width)),
                    markers,
                    marker_reach,
                    #[cfg(feature = "rough-svg")]
                    centerline: shoal
                        .and_then(|shoal| shoal.rough_centerlines.get(idx)?.as_deref()),
                },
                diagram_id,
                (&format!("c4-rel-{idx}-label-cutout"), root_bounds, captions),
                &mut relation_points,
                context.work_meter,
            )?;
        }
        if !is_shoal {
            let trim = canonical_marker.map_or(0.0, |marker| marker.routing().trim);
            let trim = [marker_start, marker_end].map(|marked| if marked { trim } else { 0.0 });
            let edge_style = native.map(|theme| theme.edge_style);
            let straight = match c4_relation_shaft(rel, idx, edge_style, trim) {
                C4RelationShaft::Line([ax, ay], [bx, by]) => {
                    let _ = write!(
                        &mut out,
                        r#"<line x1="{}" y1="{}" x2="{}" y2="{}" stroke-width="{}" stroke="{}""#,
                        fmt(ax),
                        fmt(ay),
                        fmt(bx),
                        fmt(by),
                        fmt(connector_width),
                        escape_attr(stroke_color),
                    );
                    true
                }
                shaft => {
                    let d = match shaft {
                        C4RelationShaft::Orthogonal([ax, ay], mid_x, [bx, by]) => format!(
                            "M{} {} H{} V{} H{}",
                            fmt(ax),
                            fmt(ay),
                            fmt(mid_x),
                            fmt(by),
                            fmt(bx),
                        ),
                        C4RelationShaft::Quadratic([ax, ay], [cx, cy], [bx, by]) => format!(
                            "M{} {} Q{} {} {} {}",
                            fmt(ax),
                            fmt(ay),
                            fmt(cx),
                            fmt(cy),
                            fmt(bx),
                            fmt(by),
                        ),
                        C4RelationShaft::Line(..) => unreachable!(),
                    };
                    let _ = write!(
                        &mut out,
                        r#"<path fill="none" stroke-width="{}" stroke="{}" d="{}""#,
                        fmt(connector_width),
                        escape_attr(stroke_color),
                        escape_attr(&d),
                    );
                    false
                }
            };
            out.checkpoint()?;
            write_relation_markers(&mut out, diagram_id, markers)?;
            if straight {
                out.push_str(r#" style="fill: none;"/>"#);
            } else {
                out.push_str("/>");
            }
            out.checkpoint()?;
        }
        context.work_meter.checkpoint(OperationPhase::Emit)?;

        #[cfg(feature = "layout-shoal")]
        if let Some(route) = canonical {
            let Some(label_origin) = &route.label_origin else {
                if !metadata_end.is_empty() {
                    out.push_str(metadata_end);
                    out.checkpoint()?;
                }
                continue;
            };
            routed::open_label(
                &mut out,
                rel,
                route,
                label_origin,
                local_background,
                label_ink,
            )?;
        }
        let [midx, midy] = if is_shoal {
            [-rel.label.width / 2.0, rel.label.y]
        } else {
            c4_relation_label_origin(rel)
        };

        let message_style = typography_theme.message_font();
        let message_font = &message_style.measurement_style;
        let message_family = message_style.css_font_family.as_str();
        let message_weight = message_font.font_weight.as_deref().unwrap_or("normal");
        let message_size = message_style.css_font_size_px.expect("legacy message size");
        #[cfg(feature = "layout-shoal")]
        if let Some(reference) = canonical.and_then(|route| route.label_reference.as_deref()) {
            c4_write_text_by_tspan(
                &mut out,
                C4TspanText {
                    content: &reference.text,
                    line_count: reference.line_count,
                    x: -reference.width / 2.0,
                    y: reference.y,
                    width: reference.width,
                    font_family: message_family,
                    font_size: message_size,
                    font_weight: message_weight,
                    attrs: &[("fill", text_color)],
                    shoal: true,
                    row_widths: &[],
                },
            )?;
        }
        c4_write_text_by_tspan(
            &mut out,
            C4TspanText {
                content: &rel.label.text,
                line_count: rel.label.line_count,
                x: midx,
                y: midy,
                width: rel.label.width,
                font_family: message_family,
                font_size: message_size,
                font_weight: message_weight,
                attrs: &[("fill", text_color)],
                shoal: is_shoal,
                row_widths: &[],
            },
        )?;
        if let Some(techn) = &rel.techn
            && !techn.text.trim().is_empty()
        {
            let techn_text = format!("[{}]", techn.text);
            let width = rel.label.width.max(techn.width);
            c4_write_text_by_tspan(
                &mut out,
                C4TspanText {
                    content: &techn_text,
                    line_count: techn.line_count,
                    x: if is_shoal { -width / 2.0 } else { midx },
                    y: if is_shoal {
                        techn.y
                    } else {
                        midy + message_size + C4_TECHNOLOGY_GAP
                    },
                    width,
                    font_family: message_family,
                    font_size: message_size,
                    font_weight: message_weight,
                    attrs: &[("fill", text_color), ("font-style", "italic")],
                    shoal: is_shoal,
                    row_widths: &[],
                },
            )?;
        }
        if is_shoal {
            out.push_str("</g></g>");
            out.checkpoint()?;
        }
        if !metadata_end.is_empty() {
            out.push_str(metadata_end);
            out.checkpoint()?;
        }
    }
    out.push_str("</g>");
    out.checkpoint()?;

    if let (Some(title), Some(viewport)) = (measured_title, &mut painted) {
        let at = viewport.place_title(title.extents(), 12.0)?;
        let style = native.map_or_else(
            || format!("fill:{}", typography_theme.common_css().text_color()),
            |native| {
                format!(
                    "fill:{};font-family:{};font-weight:{}",
                    native.title_ink, native.title_family, native.title_weight
                )
            },
        );
        title.write_text(&mut out, "c4-diagram-title", at, &style)?;
    } else if let Some(title) = title {
        let _ = write!(
            &mut out,
            r#"<text x="{}" y="{}">{}</text>"#,
            fmt(legacy_title_at[0]),
            fmt(legacy_title_at[1]),
            escape_xml(title),
        );
        out.checkpoint()?;
    }

    if defer_viewport {
        let spec = c4_root_spec(root_bounds, painted, margins, use_max_width);
        root_document = context
            .viewport
            .finish_document(&mut out, root_document, spec)?;
    }
    out.push_str("</svg>");
    context.work_meter.checkpoint(OperationPhase::Emit)?;
    root_document.complete(out.finish()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fmt;
    use std::ops::Range;

    #[derive(Default)]
    struct RejectAfterFirstWrite {
        write_attempts: usize,
        rejected: bool,
        retained: String,
    }

    impl RejectAfterFirstWrite {
        fn record_write(&mut self, value: &str) -> fmt::Result {
            self.write_attempts += 1;
            if self.write_attempts == 1 {
                self.rejected = true;
                return Err(fmt::Error);
            }
            self.retained.push_str(value);
            Ok(())
        }
    }

    impl fmt::Write for RejectAfterFirstWrite {
        fn write_str(&mut self, value: &str) -> fmt::Result {
            self.record_write(value)
        }
    }

    impl SvgOutput for RejectAfterFirstWrite {
        fn push_str(&mut self, value: &str) {
            let _ = self.record_write(value);
        }

        fn push(&mut self, value: char) {
            let mut encoded = [0u8; 4];
            let _ = self.record_write(value.encode_utf8(&mut encoded));
        }

        fn len(&self) -> usize {
            self.retained.len()
        }

        fn as_str(&self) -> &str {
            self.retained.as_str()
        }

        fn replace_range(&mut self, range: Range<usize>, replacement: &str) -> Result<()> {
            self.retained.replace_range(range, replacement);
            Ok(())
        }

        fn checkpoint(&mut self) -> Result<()> {
            if self.rejected {
                Err(Error::InvalidModel {
                    message: "test SVG sink rejected the first write".to_string(),
                })
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn c4_text_lines_stop_after_the_first_svg_sink_failure() {
        let mut out = RejectAfterFirstWrite::default();

        let error = c4_write_text_by_tspan(
            &mut out,
            C4TspanText {
                content: "first<br>second<br>third",
                line_count: 3,
                x: 0.0,
                y: 0.0,
                width: 100.0,
                font_family: "sans-serif",
                font_size: 16.0,
                font_weight: "normal",
                attrs: &[("fill", "#444444")],
                shoal: false,
                row_widths: &[],
            },
        )
        .expect_err("the rejecting sink must stop C4 text emission");

        assert!(matches!(error, Error::InvalidModel { .. }));
        assert_eq!(
            out.write_attempts, 1,
            "C4 text emission must stop at the first failed sink checkpoint"
        );
    }

    #[test]
    fn c4_css_honors_mermaid_11_16_person_and_common_theme_options() {
        let mut css = String::new();
        write_c4_css_with_typography(
            &mut css,
            "c4",
            &prepared_css_for_test(&json!({
                "themeVariables": {
                    "personBorder": "#112233",
                    "personBkg": "#445566",
                    "textColor": "#778899",
                    "nodeBorder": "#aabbcc",
                    "strokeWidth": 2
                }
            })),
        )
        .expect("write C4 CSS");

        assert!(css.contains("#c4{"));
        assert!(css.contains("fill:#778899;"));
        assert!(css.contains("#c4 .person{stroke:#112233;fill:#445566;}"));
        assert!(
            css.contains(r#"#c4 [data-look="neo"].node path{stroke:#aabbcc;stroke-width:2px;}"#)
        );
        assert!(
            css.find("#c4 .person") < css.find(r#"#c4 [data-look="neo"].node path"#),
            "diagram-specific C4 rules must precede Mermaid's common Neo suffix"
        );
        assert!(css.ends_with(
            r#"#c4 :root{--mermaid-font-family:"trebuchet ms",verdana,arial,sans-serif;}"#
        ));
    }

    #[test]
    fn c4_css_does_not_treat_authored_font_family_as_an_internal_placeholder() {
        let authored_font_family = "__MERMAN_C4_DIAGRAM_ID_PROJECTION__";
        let mut css = String::new();
        write_c4_css_with_typography(
            &mut css,
            "c4",
            &prepared_css_for_test(&json!({
                "fontFamily": authored_font_family,
            })),
        )
        .expect("write C4 CSS");

        assert!(css.contains(authored_font_family));
    }

    fn prepared_css_for_test(config: &serde_json::Value) -> C4TypographyThemePlan {
        let model = serde_json::from_value(json!({})).expect("empty C4 model");
        let mut plan = C4TypographyThemePlan::resolve(
            None,
            &super::super::test_config(config.clone()),
            &model,
        );
        plan.use_config_root_css_for_test(config);
        plan
    }
}
