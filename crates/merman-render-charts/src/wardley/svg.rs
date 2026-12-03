use std::fmt::Write as _;

use merman_model::{OperationPhase, families::wardley::WardleyDiagramModel};
use merman_render_core::{
    Bounds, Result,
    number_format::canonical_number as fmt,
    resources::OperationWorkMeter,
    root_svg::{self, RootViewportContext, RootedSvg},
    svg_css::SvgId,
    svg_output::{BoundedSvgOutput, SvgOutput},
    text::TextMeasurer,
    xml::{escape_attr_display, escape_xml_display},
};

use super::{
    WardleyAnnotationsBoxLayout, WardleyArrowLayout, WardleyCircleLayout, WardleyDiagramLayout,
    WardleyDominantBaseline, WardleyFontWeight, WardleyLineLayout, WardleyNodeShapeLayout,
    WardleySourceOverlayLayout, WardleyStyle, WardleyTextAnchor, WardleyTextLayout,
    font_size::WardleyFontSize,
    theme::{WardleyPaintBinding, WardleyTextRole},
};

fn text_anchor(anchor: WardleyTextAnchor) -> &'static str {
    match anchor {
        WardleyTextAnchor::Start => "start",
        WardleyTextAnchor::Middle => "middle",
    }
}

fn font_weight(weight: WardleyFontWeight) -> &'static str {
    match weight {
        WardleyFontWeight::Normal => "normal",
        WardleyFontWeight::Bold => "bold",
    }
}

fn dominant_baseline(baseline: WardleyDominantBaseline) -> &'static str {
    match baseline {
        WardleyDominantBaseline::Auto => "auto",
        WardleyDominantBaseline::Middle => "middle",
        WardleyDominantBaseline::Central => "central",
    }
}

struct WardleyTextStyle<'a> {
    class: Option<&'a str>,
    fill: &'a str,
    include_font_weight: bool,
}

struct TextPaint<'a> {
    style: &'a WardleyStyle,
    viewport: Option<&'a Bounds>,
    measurer: Option<&'a dyn TextMeasurer>,
    work: &'a OperationWorkMeter,
}

fn write_text(
    out: &mut impl SvgOutput,
    text: &WardleyTextLayout,
    style: WardleyTextStyle<'_>,
    role: WardleyTextRole,
    paint: &TextPaint<'_>,
) -> Result<()> {
    let wardley_style = paint.style;
    let fallback_size;
    let font_size = match wardley_style.font_size(role) {
        Some(size) => size,
        None => {
            fallback_size = WardleyFontSize::numeric(text.font_size);
            &fallback_size
        }
    };
    out.push_str("<text");
    if let Some(class) = style.class {
        let _ = write!(out, r#" class="{}""#, escape_attr_display(class));
    }
    let _ = write!(
        out,
        r#" x="{}" y="{}" fill="{}" font-size="{}""#,
        ryu_js::Buffer::new().format(text.x),
        ryu_js::Buffer::new().format(text.y),
        escape_attr_display(style.fill),
        escape_attr_display(&font_size.css)
    );
    if role == WardleyTextRole::Title
        && let Some(family) = wardley_style.native_title_family()
    {
        let _ = write!(out, r#" font-family="{}""#, escape_attr_display(family));
    }
    if let Some(weight) = wardley_style.native_font_weight(role) {
        let _ = write!(out, r#" font-weight="{weight}""#);
    } else if style.include_font_weight {
        let _ = write!(out, r#" font-weight="{}""#, font_weight(text.font_weight));
    }
    let _ = write!(out, r#" text-anchor="{}""#, text_anchor(text.text_anchor));
    if let Some(baseline) = text.dominant_baseline {
        let _ = write!(
            out,
            r#" dominant-baseline="{}""#,
            dominant_baseline(baseline)
        );
    }
    if let Some(rotation) = text.rotation {
        let _ = write!(
            out,
            r#" transform="rotate({} {} {})""#,
            fmt(rotation.degrees),
            fmt(rotation.cx),
            fmt(rotation.cy)
        );
    }
    if let (Some(viewport), Some(measurer)) = (paint.viewport, paint.measurer) {
        paint.work.charge_emit_work(text.text.len())?;
        if let Some(length) =
            super::geometry::viewport_text_length(text, role, wardley_style, measurer, viewport)
        {
            let _ = write!(
                out,
                r#" textLength="{}" lengthAdjust="spacingAndGlyphs""#,
                fmt(length)
            );
        }
    }
    let _ = write!(out, ">{}</text>", escape_xml_display(&text.text));
    out.checkpoint()
}

fn write_line(
    out: &mut impl SvgOutput,
    line: WardleyLineLayout,
    class: Option<&str>,
    stroke: &str,
    stroke_width: Option<f64>,
    dash: Option<&str>,
) -> Result<()> {
    out.push_str("<line");
    if let Some(class) = class {
        let _ = write!(out, r#" class="{}""#, escape_attr_display(class));
    }
    let _ = write!(
        out,
        r#" x1="{}" x2="{}" y1="{}" y2="{}" stroke="{}""#,
        fmt(line.x1),
        fmt(line.x2),
        fmt(line.y1),
        fmt(line.y2),
        escape_attr_display(stroke)
    );
    if let Some(stroke_width) = stroke_width {
        let _ = write!(out, r#" stroke-width="{}""#, fmt(stroke_width));
    }
    if let Some(dash) = dash {
        let _ = write!(out, r#" stroke-dasharray="{}""#, escape_attr_display(dash));
    }
    out.push_str("/>");
    out.checkpoint()
}

fn write_circle(
    out: &mut impl SvgOutput,
    class: Option<&str>,
    circle: WardleyCircleLayout,
    fill: &str,
    stroke: &str,
    stroke_width: f64,
) -> Result<()> {
    out.push_str("<circle");
    if let Some(class) = class {
        let _ = write!(out, r#" class="{}""#, escape_attr_display(class));
    }
    let _ = write!(
        out,
        r#" cx="{}" cy="{}" r="{}" fill="{}" stroke="{}" stroke-width="{}"/>"#,
        fmt(circle.center.x),
        fmt(circle.center.y),
        fmt(circle.radius),
        escape_attr_display(fill),
        escape_attr_display(stroke),
        fmt(stroke_width)
    );
    out.checkpoint()
}

fn write_accessibility(
    out: &mut impl SvgOutput,
    diagram_id: SvgId<'_>,
    acc_title: Option<&str>,
    acc_descr: Option<&str>,
) -> Result<()> {
    if let Some(title) = acc_title {
        let _ = write!(
            out,
            r#"<title id="chart-title-{}">{}</title>"#,
            escape_attr_display(diagram_id),
            escape_xml_display(title)
        );
        out.checkpoint()?;
    }
    if let Some(description) = acc_descr {
        let _ = write!(
            out,
            r#"<desc id="chart-desc-{}">{}</desc>"#,
            escape_attr_display(diagram_id),
            escape_xml_display(description)
        );
        out.checkpoint()?;
    }
    Ok(())
}

fn write_axes(
    out: &mut impl SvgOutput,
    layout: &WardleyDiagramLayout,
    paint: &TextPaint<'_>,
) -> Result<()> {
    let theme = paint.style.paint_binding();
    out.push_str(r#"<g class="wardley-axes">"#);
    out.checkpoint()?;
    write_line(
        out,
        layout.axes.x_axis,
        None,
        &theme.axis_color,
        Some(theme.connector_width),
        None,
    )?;
    write_line(
        out,
        layout.axes.y_axis,
        None,
        &theme.axis_color,
        Some(theme.connector_width),
        None,
    )?;
    write_text(
        out,
        &layout.axes.x_label,
        WardleyTextStyle {
            class: Some("wardley-axis-label wardley-axis-label-x"),
            fill: &theme.axis_text_color,
            include_font_weight: true,
        },
        WardleyTextRole::AxisLabel,
        paint,
    )?;
    write_text(
        out,
        &layout.axes.y_label,
        WardleyTextStyle {
            class: Some("wardley-axis-label wardley-axis-label-y"),
            fill: &theme.axis_text_color,
            include_font_weight: true,
        },
        WardleyTextRole::AxisLabel,
        paint,
    )?;
    out.push_str("</g>");
    out.checkpoint()
}

fn write_stages(
    out: &mut impl SvgOutput,
    layout: &WardleyDiagramLayout,
    paint: &TextPaint<'_>,
) -> Result<()> {
    let theme = paint.style.paint_binding();
    if layout.stages.is_empty() {
        return Ok(());
    }
    out.push_str(r#"<g class="wardley-stages">"#);
    out.checkpoint()?;
    for stage in &layout.stages {
        if let Some(divider) = stage.divider {
            write_line(
                out,
                divider,
                None,
                &theme.stage_divider_color,
                Some(1.0),
                Some("5 5"),
            )?;
            let insert_at = out.len() - 2;
            out.replace_range(insert_at..insert_at, r#" opacity="0.8""#)?;
        }
        write_text(
            out,
            &stage.label,
            WardleyTextStyle {
                class: Some("wardley-stage-label"),
                fill: &theme.axis_text_color,
                include_font_weight: false,
            },
            WardleyTextRole::StageLabel,
            paint,
        )?;
    }
    out.push_str("</g>");
    out.checkpoint()
}

fn write_grid(
    out: &mut impl SvgOutput,
    layout: &WardleyDiagramLayout,
    theme: &WardleyPaintBinding,
) -> Result<()> {
    if layout.grid.is_empty() {
        return Ok(());
    }
    out.push_str(r#"<g class="wardley-grid">"#);
    out.checkpoint()?;
    for grid in &layout.grid {
        write_line(
            out,
            grid.vertical,
            None,
            &theme.grid_color,
            None,
            Some("2 6"),
        )?;
        write_line(
            out,
            grid.horizontal,
            None,
            &theme.grid_color,
            None,
            Some("2 6"),
        )?;
    }
    out.push_str("</g>");
    out.checkpoint()
}

fn write_pipelines(
    out: &mut impl SvgOutput,
    layout: &WardleyDiagramLayout,
    model: &WardleyDiagramModel,
    theme: &WardleyPaintBinding,
) -> Result<()> {
    if model.pipelines.is_empty() {
        return Ok(());
    }

    out.push_str(r#"<g class="wardley-pipelines">"#);
    out.checkpoint()?;
    for pipeline in &layout.pipeline_boxes {
        let rect = pipeline.rect;
        let _ = write!(
            out,
            r#"<rect class="wardley-pipeline-box" x="{}" y="{}" width="{}" height="{}" fill="none" stroke="{}" stroke-width="1.5" rx="{}" ry="{}"/>"#,
            fmt(rect.x),
            fmt(rect.y),
            fmt(rect.width),
            fmt(rect.height),
            escape_attr_display(&theme.axis_color),
            fmt(rect.corner_radius),
            fmt(rect.corner_radius)
        );
        out.checkpoint()?;
    }
    out.push_str("</g>");
    out.checkpoint()?;

    out.push_str(r#"<g class="wardley-pipeline-links">"#);
    out.checkpoint()?;
    for link in &layout.pipeline_links {
        write_line(
            out,
            link.line,
            Some("wardley-pipeline-evolution-link"),
            &theme.link_stroke,
            Some(theme.connector_width),
            Some("4 4"),
        )?;
    }
    out.push_str("</g>");
    out.checkpoint()
}

fn write_links(
    out: &mut impl SvgOutput,
    layout: &WardleyDiagramLayout,
    diagram_id: SvgId<'_>,
    paint: &TextPaint<'_>,
) -> Result<()> {
    let (theme, work_meter) = (paint.style.paint_binding(), paint.work);
    out.push_str(r#"<g class="wardley-links">"#);
    out.checkpoint()?;
    for link in &layout.links {
        work_meter.checkpoint(OperationPhase::Emit)?;
        // A point has no segment or flow direction to paint. Its authored label is emitted below.
        if link.line.x1 == link.line.x2 && link.line.y1 == link.line.y2 {
            continue;
        }
        let class = if link.dashed {
            "wardley-link wardley-link--dashed"
        } else {
            "wardley-link"
        };
        write_line(
            out,
            link.line,
            Some(class),
            &theme.link_stroke,
            Some(theme.connector_width),
            link.dashed.then_some("6 6"),
        )?;
        let insert_at = out.len() - 2;
        let mut marker_attrs = String::new();
        if link.markers.end {
            let _ = write!(
                marker_attrs,
                r#" marker-end="url(#link-arrow-end-{diagram_id})""#,
            );
        }
        if link.markers.start {
            let _ = write!(
                marker_attrs,
                r#" marker-start="url(#link-arrow-start-{diagram_id})""#,
            );
        }
        out.replace_range(insert_at..insert_at, &marker_attrs)?;
        work_meter.checkpoint(OperationPhase::Emit)?;
    }
    for link in &layout.links {
        if let Some(label) = &link.label {
            write_text(
                out,
                label,
                WardleyTextStyle {
                    class: Some("wardley-link-label"),
                    fill: &theme.axis_text_color,
                    include_font_weight: false,
                },
                WardleyTextRole::LinkLabel,
                paint,
            )?;
        }
    }
    out.push_str("</g>");
    out.checkpoint()
}

fn write_trends(
    out: &mut impl SvgOutput,
    layout: &WardleyDiagramLayout,
    theme: &WardleyPaintBinding,
    diagram_id: SvgId<'_>,
    work_meter: &OperationWorkMeter,
) -> Result<()> {
    out.push_str(r#"<g class="wardley-trends">"#);
    out.checkpoint()?;
    for trend in &layout.trends {
        work_meter.checkpoint(OperationPhase::Emit)?;
        write_line(
            out,
            trend.line,
            Some("wardley-trend"),
            &theme.evolution_stroke,
            Some(1.0),
            Some("4 4"),
        )?;
        let insert_at = out.len() - 2;
        let marker_attr = format!(r#" marker-end="url(#arrow-{diagram_id})""#);
        out.replace_range(insert_at..insert_at, &marker_attr)?;
        work_meter.checkpoint(OperationPhase::Emit)?;
    }
    out.push_str("</g>");
    out.checkpoint()
}

fn write_source_overlay(
    out: &mut impl SvgOutput,
    overlay: &WardleySourceOverlayLayout,
    theme: &WardleyPaintBinding,
) -> Result<()> {
    let (fill, stroke) = match overlay {
        WardleySourceOverlayLayout::Build { .. } => (&theme.build_fill, &theme.build_stroke),
        WardleySourceOverlayLayout::Buy { .. } => (&theme.buy_fill, &theme.component_stroke),
        WardleySourceOverlayLayout::Outsource { .. } => {
            (&theme.outsource_fill, &theme.component_stroke)
        }
        WardleySourceOverlayLayout::Market { .. } => (&theme.market_fill, &theme.component_stroke),
    };
    match overlay {
        WardleySourceOverlayLayout::Build { circle } => write_circle(
            out,
            Some("wardley-build-overlay"),
            *circle,
            fill,
            stroke,
            1.0,
        ),
        WardleySourceOverlayLayout::Buy { circle } => {
            write_circle(out, Some("wardley-buy-overlay"), *circle, fill, stroke, 1.0)
        }
        WardleySourceOverlayLayout::Outsource { circle } => write_circle(
            out,
            Some("wardley-outsource-overlay"),
            *circle,
            fill,
            stroke,
            1.0,
        ),
        WardleySourceOverlayLayout::Market {
            outer_circle,
            connectors,
            dots,
        } => {
            write_circle(
                out,
                Some("wardley-market-overlay"),
                *outer_circle,
                fill,
                stroke,
                1.0,
            )?;
            for connector in connectors {
                write_line(
                    out,
                    *connector,
                    Some("wardley-market-line"),
                    stroke,
                    Some(1.0),
                    None,
                )?;
            }
            for dot in dots {
                write_circle(out, Some("wardley-market-dot"), *dot, fill, stroke, 2.0)?;
            }
            Ok(())
        }
    }
}

fn write_nodes(
    out: &mut impl SvgOutput,
    layout: &WardleyDiagramLayout,
    paint: &TextPaint<'_>,
) -> Result<()> {
    let theme = paint.style.paint_binding();
    out.push_str(r#"<g class="wardley-nodes">"#);
    out.checkpoint()?;
    for node in &layout.nodes {
        out.push_str(r#"<g class="wardley-node"#);
        if let Some(class_name) = node.class_name.as_deref().filter(|class| !class.is_empty()) {
            let _ = write!(out, " wardley-node--{}", escape_attr_display(class_name));
        }
        out.push_str(r#"">"#);
        out.checkpoint()?;

        if let Some(overlay) = &node.source_overlay {
            write_source_overlay(out, overlay, theme)?;
        }
        let fill = &theme.component_fill;
        let stroke = &theme.component_stroke;
        match &node.shape {
            WardleyNodeShapeLayout::Circle { circle } => {
                write_circle(out, None, *circle, fill, stroke, 1.0)?
            }
            WardleyNodeShapeLayout::PipelineSquare { rect } => {
                let _ = write!(
                    out,
                    r#"<rect x="{}" y="{}" width="{}" height="{}" fill="{}" stroke="{}" stroke-width="1"/>"#,
                    fmt(rect.x),
                    fmt(rect.y),
                    fmt(rect.width),
                    fmt(rect.height),
                    escape_attr_display(fill),
                    escape_attr_display(stroke)
                );
                out.checkpoint()?;
            }
            WardleyNodeShapeLayout::Anchor | WardleyNodeShapeLayout::None => {}
        }
        if let Some(inertia) = node.inertia {
            write_line(
                out,
                inertia,
                Some("wardley-inertia"),
                &theme.component_stroke,
                Some(6.0),
                None,
            )?;
        }
        let (label_fill, label_role) = match node.class_name.as_deref() {
            Some("evolved") => (&theme.evolution_stroke, WardleyTextRole::EvolvedLabel),
            Some("anchor") => (&theme.anchor_label_color, WardleyTextRole::AnchorLabel),
            _ => (&theme.component_label_color, WardleyTextRole::NodeLabel),
        };
        write_text(
            out,
            &node.label_layout,
            WardleyTextStyle {
                class: Some("wardley-node-label"),
                fill: label_fill,
                include_font_weight: true,
            },
            label_role,
            paint,
        )?;
        out.push_str("</g>");
        out.checkpoint()?;
    }
    out.push_str("</g>");
    out.checkpoint()
}

fn write_annotations_box(
    out: &mut impl SvgOutput,
    annotations_box: &WardleyAnnotationsBoxLayout,
    paint: &TextPaint<'_>,
) -> Result<()> {
    let theme = paint.style.paint_binding();
    out.push_str(r#"<g class="wardley-annotations-box">"#);
    out.checkpoint()?;
    if let Some(rect) = annotations_box.rect {
        let _ = write!(
            out,
            r#"<rect x="{}" y="{}" width="{}" height="{}" fill="{}" stroke="{}" stroke-width="1.5" rx="{}" ry="{}"/>"#,
            fmt(rect.x),
            fmt(rect.y),
            fmt(rect.width),
            fmt(rect.height),
            escape_attr_display(&theme.annotation_fill),
            escape_attr_display(&theme.axis_color),
            fmt(rect.corner_radius),
            fmt(rect.corner_radius)
        );
        out.checkpoint()?;
    }
    for line in &annotations_box.lines {
        write_text(
            out,
            line,
            WardleyTextStyle {
                class: None,
                fill: &theme.annotation_text,
                include_font_weight: false,
            },
            WardleyTextRole::AnnotationBoxLine,
            paint,
        )?;
    }
    out.push_str("</g>");
    out.checkpoint()
}

fn write_annotations(
    out: &mut impl SvgOutput,
    layout: &WardleyDiagramLayout,
    paint: &TextPaint<'_>,
) -> Result<()> {
    let theme = paint.style.paint_binding();
    if layout.annotations.is_empty() {
        return Ok(());
    }
    out.push_str(r#"<g class="wardley-annotations">"#);
    out.checkpoint()?;
    for annotation in &layout.annotations {
        for segment in &annotation.segments {
            write_line(
                out,
                *segment,
                Some("wardley-annotation-line"),
                &theme.axis_color,
                Some(1.5),
                Some("4 4"),
            )?;
        }
        for point in &annotation.points {
            out.push_str(r#"<g class="wardley-annotation">"#);
            out.checkpoint()?;
            write_circle(
                out,
                None,
                WardleyCircleLayout {
                    center: point.center,
                    radius: point.radius,
                },
                &theme.annotation_fill,
                &theme.axis_color,
                1.5,
            )?;
            write_text(
                out,
                &point.label,
                WardleyTextStyle {
                    class: None,
                    fill: &theme.annotation_text,
                    include_font_weight: true,
                },
                WardleyTextRole::AnnotationPoint,
                paint,
            )?;
            out.push_str("</g>");
            out.checkpoint()?;
        }
    }
    if let Some(annotations_box) = &layout.annotations_box {
        write_annotations_box(out, annotations_box, paint)?;
    }
    out.push_str("</g>");
    out.checkpoint()
}

fn write_notes(
    out: &mut impl SvgOutput,
    layout: &WardleyDiagramLayout,
    paint: &TextPaint<'_>,
) -> Result<()> {
    let theme = paint.style.paint_binding();
    if layout.notes.is_empty() {
        return Ok(());
    }
    out.push_str(r#"<g class="wardley-notes">"#);
    out.checkpoint()?;
    for note in &layout.notes {
        write_text(
            out,
            &note.text,
            WardleyTextStyle {
                class: None,
                fill: &theme.axis_text_color,
                include_font_weight: true,
            },
            WardleyTextRole::Note,
            paint,
        )?;
    }
    out.push_str("</g>");
    out.checkpoint()
}

fn write_arrow(
    out: &mut impl SvgOutput,
    arrow: &WardleyArrowLayout,
    role: WardleyTextRole,
    paint: &TextPaint<'_>,
) -> Result<()> {
    let theme = paint.style.paint_binding();
    out.push_str(r#"<path d="M "#);
    out.checkpoint()?;
    for (index, point) in arrow.path.iter().enumerate() {
        if index > 0 {
            out.push_str(" L ");
        }
        let _ = write!(out, "{} {}", fmt(point.x), fmt(point.y));
        out.checkpoint()?;
    }
    let _ = write!(
        out,
        r#" Z" fill="{}" stroke="{}" stroke-width="1"/>"#,
        escape_attr_display(&theme.arrow_fill),
        escape_attr_display(&theme.component_stroke)
    );
    out.checkpoint()?;
    write_text(
        out,
        &arrow.label,
        WardleyTextStyle {
            class: None,
            fill: &theme.arrow_text,
            include_font_weight: true,
        },
        role,
        paint,
    )
}

fn write_arrows(
    out: &mut impl SvgOutput,
    class: &str,
    arrows: &[WardleyArrowLayout],
    role: WardleyTextRole,
    paint: &TextPaint<'_>,
) -> Result<()> {
    if arrows.is_empty() {
        return Ok(());
    }
    let _ = write!(out, r#"<g class="{}">"#, escape_attr_display(class));
    out.checkpoint()?;
    for arrow in arrows {
        write_arrow(out, arrow, role, paint)?;
    }
    out.push_str("</g>");
    out.checkpoint()
}

fn write_marker_path(out: &mut impl SvgOutput, path: &str, fill: &str) -> Result<()> {
    let _ = write!(
        out,
        r#"<path d="{}" fill="{}" stroke="none"/>"#,
        path,
        escape_attr_display(fill)
    );
    out.checkpoint()
}

fn write_defs(
    out: &mut impl SvgOutput,
    diagram_id: SvgId<'_>,
    theme: &WardleyPaintBinding,
) -> Result<()> {
    let diagram_id = escape_attr_display(diagram_id);
    let _ = write!(
        out,
        r#"<defs><marker id="arrow-{diagram_id}" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">"#
    );
    write_marker_path(out, "M 0 0 L 10 5 L 0 10 z", &theme.evolution_stroke)?;
    let _ = write!(
        out,
        r#"</marker><marker id="link-arrow-end-{diagram_id}" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="5" markerHeight="5" orient="auto">"#
    );
    write_marker_path(out, "M 0 0 L 10 5 L 0 10 z", &theme.link_stroke)?;
    let _ = write!(
        out,
        r#"</marker><marker id="link-arrow-start-{diagram_id}" viewBox="0 0 10 10" refX="1" refY="5" markerWidth="5" markerHeight="5" orient="auto">"#
    );
    write_marker_path(out, "M 10 0 L 0 5 L 10 10 z", &theme.link_stroke)?;
    out.push_str("</marker></defs>");
    out.checkpoint()
}

/// Operation context for the Wardley document before shared SVG finalization.
pub struct WardleySvgContext<'a> {
    pub diagram_id: SvgId<'a>,
    pub viewport: RootViewportContext<'a>,
    pub work_meter: &'a OperationWorkMeter,
    /// Whether the session supplies a canvas paint, including an explicit transparent paint.
    pub has_host_canvas: bool,
}

/// Emits the complete Wardley document from its paired layout and resolved style.
pub fn render_wardley_svg(
    layout: &WardleyDiagramLayout,
    model: &WardleyDiagramModel,
    wardley_style: &WardleyStyle,
    context: &WardleySvgContext<'_>,
) -> Result<RootedSvg> {
    render_document(layout, model, wardley_style, context, None)
}

/// Keeps the measured width of labels bordering the native viewport during standalone painting.
#[doc(hidden)]
pub fn render_wardley_svg_with_measured_text(
    layout: &WardleyDiagramLayout,
    model: &WardleyDiagramModel,
    wardley_style: &WardleyStyle,
    context: &WardleySvgContext<'_>,
    measurer: &dyn TextMeasurer,
) -> Result<RootedSvg> {
    render_document(layout, model, wardley_style, context, Some(measurer))
}

fn render_document(
    layout: &WardleyDiagramLayout,
    model: &WardleyDiagramModel,
    wardley_style: &WardleyStyle,
    context: &WardleySvgContext<'_>,
    measurer: Option<&dyn TextMeasurer>,
) -> Result<RootedSvg> {
    let diagram_id = context.diagram_id;
    let work_meter = context.work_meter;
    let acc_title = model.acc_title.as_deref().filter(|value| !value.is_empty());
    let acc_descr = model.acc_descr.as_deref().filter(|value| !value.is_empty());
    let aria_labelledby = acc_title.map(|_| format!("chart-title-{diagram_id}"));
    let aria_describedby = acc_descr.map(|_| format!("chart-desc-{diagram_id}"));
    let theme = wardley_style.paint_binding();
    let canvas = Bounds {
        min_x: 0.0,
        min_y: 0.0,
        max_x: layout.width,
        max_y: layout.height,
    };
    let text = TextPaint {
        style: wardley_style,
        viewport: wardley_style
            .is_native()
            .then(|| layout.bounds.as_ref().unwrap_or(&canvas)),
        measurer,
        work: work_meter,
    };

    let root_bounds = layout.bounds.as_ref().map_or_else(
        || root_svg::DiagramBounds::from_view_box(0.0, 0.0, layout.width, layout.height),
        |bounds| {
            root_svg::DiagramBounds::from_extents(
                bounds.min_x,
                bounds.min_y,
                bounds.max_x,
                bounds.max_y,
                0.0,
            )
        },
    );
    let root_spec = root_svg::RootViewportSpec::mermaid(root_bounds, layout.use_max_width);
    let mut root_chrome = root_svg::RootChrome::new(diagram_id, "wardley");
    root_chrome.aria_labelledby = aria_labelledby.as_deref();
    root_chrome.aria_describedby = aria_describedby.as_deref();
    root_chrome.dom.trailing_newline = false;

    let mut out = BoundedSvgOutput::new(work_meter);
    let root_document = context
        .viewport
        .write_open(&mut out, root_spec, root_chrome)?;
    write_accessibility(&mut out, diagram_id, acc_title, acc_descr)?;

    if wardley_style.should_write_inherited_font() {
        let _ = write!(
            &mut out,
            r#"<g class="wardley-map" font-family="{}">"#,
            escape_attr_display(wardley_style.font_family_css())
        );
        out.checkpoint()?;
    } else {
        out.push_str(r#"<g class="wardley-map">"#);
        out.checkpoint()?;
    }
    if !wardley_style.is_native() && !context.has_host_canvas {
        let _ = write!(
            out,
            r#"<rect class="wardley-background" width="{}" height="{}" fill="{}"/>"#,
            fmt(layout.width),
            fmt(layout.height),
            escape_attr_display(&theme.background_color)
        );
        out.checkpoint()?;
    }
    if let Some(title) = &layout.title {
        write_text(
            &mut out,
            title,
            WardleyTextStyle {
                class: Some("wardley-title"),
                fill: wardley_style.title_color(),
                include_font_weight: true,
            },
            WardleyTextRole::Title,
            &text,
        )?;
    }
    write_axes(&mut out, layout, &text)?;
    write_stages(&mut out, layout, &text)?;
    write_grid(&mut out, layout, theme)?;
    write_pipelines(&mut out, layout, model, theme)?;
    write_links(&mut out, layout, diagram_id, &text)?;
    write_trends(&mut out, layout, theme, diagram_id, work_meter)?;
    write_nodes(&mut out, layout, &text)?;
    write_annotations(&mut out, layout, &text)?;
    write_notes(&mut out, layout, &text)?;
    write_arrows(
        &mut out,
        "wardley-accelerators",
        &layout.accelerators,
        WardleyTextRole::Accelerator,
        &text,
    )?;
    write_arrows(
        &mut out,
        "wardley-deaccelerators",
        &layout.deaccelerators,
        WardleyTextRole::Deaccelerator,
        &text,
    )?;
    out.push_str("</g>");
    out.checkpoint()?;
    write_defs(&mut out, diagram_id, theme)?;
    out.push_str("</svg>");
    work_meter.checkpoint(OperationPhase::Emit)?;
    root_document.complete(out.finish()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::families::wardley::{WardleyAxes, WardleyPipeline};
    use merman_model::{family::DiagramFamilyId, presentation::PresentationConfig};
    use merman_render_core::{
        Error,
        resources::{
            RenderResourcePolicy, ResourceLimitCause, ResourceLimitId, ResourceLimitPhase,
        },
        svg_css::SvgDiagramIdProjection,
        text::{TextMeasurer, TextMetrics, TextStyle},
    };
    use merman_theme_contract::v2::ThemeCompiler;

    use super::super::{prepare_wardley_diagram, test_support::presentation_config};

    struct TestTextMeasurer;

    impl TextMeasurer for TestTextMeasurer {
        fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
            TextMetrics {
                width: text.chars().count() as f64 * style.font_size / 2.0,
                height: style.font_size,
                line_count: 1,
            }
        }
    }

    #[test]
    fn wardley_rejects_merged_native_viewports_outside_svg_limits() {
        let native = ThemeCompiler::new()
            .compile_json(br#"{"schema_version":2,"extends":"blueprint"}"#, None)
            .unwrap();
        let config = presentation_config(serde_json::json!({
            "wardley-beta": {"width": 3e38, "nodeRadius": 8e37}
        }));
        for x in [100.0, 0.0] {
            let model: WardleyDiagramModel = serde_json::from_value(serde_json::json!({
                "nodes": [{"id": "A", "label": "A", "x": x, "y": 50.0}]
            }))
            .unwrap();
            let result = prepare_wardley_diagram(
                &model,
                None,
                &config,
                Some(native.family(DiagramFamilyId::WARDLEY.as_str())),
                &TestTextMeasurer,
            );
            assert!(
                matches!(result, Err(Error::InvalidModel { message }) if message.contains("Wardley native viewport")),
                "expected the merged viewport to exceed SVG bounds for x={x}"
            );
        }
    }

    #[test]
    fn wardley_rejects_native_pipeline_box_outside_svg_limits() {
        let native = ThemeCompiler::new()
            .compile_json(br#"{"schema_version":2,"extends":"blueprint"}"#, None)
            .unwrap();
        let config = presentation_config(serde_json::json!({
            "wardley-beta": {"width": 3e38, "height": 3e38, "nodeRadius": 3e37}
        }));
        let mut model: WardleyDiagramModel = serde_json::from_value(serde_json::json!({
            "nodes": [{"id": "child", "label": "Child", "x": 50.0, "y": 0.0}]
        }))
        .unwrap();
        let family = native.family(DiagramFamilyId::WARDLEY.as_str());
        assert!(
            prepare_wardley_diagram(&model, None, &config, Some(family), &TestTextMeasurer).is_ok()
        );
        model.pipelines.push(WardleyPipeline {
            node_id: "parent".into(),
            component_ids: vec!["child".into()],
        });
        let result =
            prepare_wardley_diagram(&model, None, &config, Some(family), &TestTextMeasurer);
        assert!(
            matches!(result, Err(Error::InvalidModel { message }) if message.contains("Wardley native viewport"))
        );
    }

    #[test]
    fn wardley_preserves_large_explicit_label_coordinates_without_expanding_native_viewport() {
        let native = ThemeCompiler::new()
            .compile_json(br#"{"schema_version":2,"extends":"blueprint"}"#, None)
            .unwrap();
        let family = native.family(DiagramFamilyId::WARDLEY.as_str());
        let config = presentation_config(serde_json::json!({}));
        let mut model: WardleyDiagramModel = serde_json::from_value(serde_json::json!({
            "nodes": [{"id": "A", "label": "A", "x": 50.0, "y": 50.0}]
        }))
        .unwrap();
        let prepare = |model: &WardleyDiagramModel| {
            prepare_wardley_diagram(model, None, &config, Some(family), &TestTextMeasurer).unwrap()
        };
        model.nodes[0].label_offset_y = Some(0.0);
        model.nodes[0].label_offset_x = Some(f64::INFINITY);
        let (infinite, _) = prepare(&model);
        model.nodes[0].label_offset_x = Some(1e39);
        let (layout, _) = prepare(&model);
        assert_eq!(layout.nodes[0].label_layout.x, 1e39);
        assert_eq!(layout.bounds, infinite.bounds);
    }

    #[test]
    fn wardley_preserves_negative_label_font_attributes_with_safe_measurement() {
        let model: WardleyDiagramModel = serde_json::from_value(serde_json::json!({
            "nodes": [{"id": "A", "label": "A", "x": 50.0, "y": 50.0}]
        }))
        .unwrap();
        for (size, expected) in [
            (serde_json::json!(-1), "-1"),
            (serde_json::json!("-1"), "-1"),
            (serde_json::json!("-1px"), "-1px"),
        ] {
            let config =
                presentation_config(serde_json::json!({"wardley-beta": {"labelFontSize": size}}));
            let (layout, style) =
                prepare_wardley_diagram(&model, None, &config, None, &TestTextMeasurer).unwrap();
            assert_eq!(layout.nodes[0].label_layout.font_size, 10.0);
            let font = style.font_size(WardleyTextRole::NodeLabel).unwrap();
            assert_eq!(font.css, expected);
            assert_eq!(font.used_px, None);
        }
    }

    #[test]
    fn wardley_classic_stage_keeps_the_authored_axis_font_size_offset() {
        let config = presentation_config(serde_json::json!({
            "wardley-beta": {"axisFontSize": 1}
        }));
        let model = WardleyDiagramModel {
            axes: WardleyAxes {
                stages: vec!["A".into()],
                ..Default::default()
            },
            ..Default::default()
        };
        let (layout, style) =
            prepare_wardley_diagram(&model, None, &config, None, &TestTextMeasurer).unwrap();
        assert_eq!(layout.stages[0].label.font_size, 0.0);
        let mut svg = String::new();
        let work = OperationWorkMeter::new(RenderResourcePolicy::trusted_native());
        let paint = TextPaint {
            style: &style,
            viewport: None,
            measurer: None,
            work: &work,
        };
        write_stages(&mut svg, &layout, &paint).unwrap();
        let document = roxmltree::Document::parse(&svg).unwrap();
        let label = document
            .descendants()
            .find(|node| node.has_tag_name("text"))
            .unwrap();
        assert_eq!(label.attribute("font-size"), Some("-1"));
    }

    #[test]
    fn wardley_evolved_model_label_keeps_its_source_evolution_paint() {
        let native = ThemeCompiler::new()
            .compile_json(br#"{"schema_version":2,"extends":"blueprint"}"#, None)
            .unwrap();
        let config = presentation_config(serde_json::json!({
            "themeVariables": { "wardley": { "evolutionStroke": "#ab1234" } }
        }));
        let model: WardleyDiagramModel = serde_json::from_value(serde_json::json!({
            "nodes": [{
                "id": "evolved", "label": "Evolved API", "x": 0.8, "y": 0.6,
                "className": "evolved"
            }]
        }))
        .unwrap();
        let (layout, style) = prepare_wardley_diagram(
            &model,
            None,
            &config,
            Some(native.family(DiagramFamilyId::WARDLEY.as_str())),
            &TestTextMeasurer,
        )
        .unwrap();
        let mut svg = String::new();
        let work = OperationWorkMeter::new(RenderResourcePolicy::trusted_native());
        let paint = TextPaint {
            style: &style,
            viewport: None,
            measurer: None,
            work: &work,
        };
        write_nodes(&mut svg, &layout, &paint).unwrap();
        let document = roxmltree::Document::parse(&svg).unwrap();
        let label = document
            .descendants()
            .find(|node| node.has_tag_name("text"))
            .unwrap();
        assert_eq!(label.attribute("fill"), Some("#ab1234"));
    }

    fn render_wardley_with_policy(policy: RenderResourcePolicy) -> Result<RootedSvg> {
        let model = WardleyDiagramModel::default();
        let (layout, style) = prepare_wardley_diagram(
            &model,
            None,
            &PresentationConfig::empty_object(),
            None,
            &TestTextMeasurer,
        )?;
        let work_meter = OperationWorkMeter::new(policy);
        let projection = SvgDiagramIdProjection::new(&work_meter);
        let diagram_id = SvgId::new("wardley-bounded")
            .unwrap()
            .with_projection(&projection);
        let context = WardleySvgContext {
            diagram_id,
            viewport: RootViewportContext::new(DiagramFamilyId::WARDLEY, diagram_id),
            work_meter: &work_meter,
            has_host_canvas: false,
        };

        render_wardley_svg(&layout, &model, &style, &context)
    }

    #[test]
    fn wardley_svg_sink_accepts_exact_max_svg_bytes_and_rejects_one_byte_less() {
        let baseline =
            render_wardley_with_policy(RenderResourcePolicy::unbounded_for_trusted_input())
                .expect("render unbounded Wardley SVG");
        let exact_bytes = baseline.len();
        assert!(exact_bytes > 1);

        let exact = render_wardley_with_policy(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxSvgBytes, exact_bytes)
                .expect("valid exact Wardley SVG ceiling"),
        )
        .expect("exact Wardley SVG sink ceiling must succeed");
        assert_eq!(exact.as_bytes(), baseline.as_bytes());

        let below_exact = exact_bytes - 1;
        let error = render_wardley_with_policy(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxSvgBytes, below_exact)
                .expect("valid below-exact Wardley SVG ceiling"),
        )
        .expect_err("one byte below the Wardley SVG sink size must fail");
        let Error::ResourceLimitExceeded(limit) = error else {
            panic!("expected Wardley MaxSvgBytes rejection, got {error}");
        };
        assert_eq!(limit.cause, ResourceLimitCause::Ceiling);
        assert_eq!(limit.phase, ResourceLimitPhase::SvgOutput);
        assert_eq!(limit.limit, ResourceLimitId::MaxSvgBytes.as_str());
        assert_eq!(limit.max, below_exact);
        assert!(limit.actual > limit.max);
        assert!(limit.explicit_overrides.iter().any(|resource_override| {
            resource_override.id == ResourceLimitId::MaxSvgBytes
                && resource_override.value == below_exact
        }));
    }
}
