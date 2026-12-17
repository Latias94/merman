use std::fmt::Write as _;

use merman_model::families::event_modeling::EventModelingDiagramModel;
use merman_render_core::{
    Result,
    number_format::canonical_number as fmt,
    resources::OperationWorkMeter,
    root_svg::{self, RootViewportContext},
    svg_css::{CssSelectorDiagramId, SvgId},
    svg_output::{BoundedSvgOutput, SvgOutput, XmlTextOutput},
    xml::{escape_attr_display, escape_attr_into, escape_xml, escape_xml_into},
};

use super::{
    BOX_TEXT_PADDING, EventModelingDiagramLayout, EventModelingPrepared,
    EventModelingPreparedLabels,
};

/// SVG identity, viewport, and work meter supplied by the render operation.
pub struct EventModelingSvgContext<'a> {
    pub diagram_id: SvgId<'a>,
    pub viewport: RootViewportContext<'a>,
    pub work_meter: &'a OperationWorkMeter,
}

/// Emits the complete bounded Event Modeling SVG document from prepared geometry and labels.
pub fn render_eventmodeling_diagram_svg(
    layout: &EventModelingDiagramLayout,
    model: &EventModelingDiagramModel,
    prepared: &EventModelingPrepared,
    context: &EventModelingSvgContext<'_>,
) -> Result<root_svg::RootedSvg> {
    let diagram_id = context.diagram_id;
    let style = &prepared.style;
    let acc_title = model.acc_title.as_deref().filter(|title| !title.is_empty());
    let acc_descr = model
        .acc_descr
        .as_deref()
        .filter(|description| !description.is_empty());
    let aria_labelledby = acc_title.map(|_| format!("chart-title-{diagram_id}"));
    let aria_describedby = acc_descr.map(|_| format!("chart-desc-{diagram_id}"));
    let theme = style.css_binding();
    let native = style.native();
    let radius = native.map_or(3.0, |style| style.form.radius);
    let lane_radius = native.map_or(3.0, |style| style.form.container_radius);
    let connector_width = native.map_or(1.0, |style| style.form.connector_width);
    let heading_baseline = native.map_or(30.0, |style| (style.heading.font_size + 15.0).max(30.0));
    let stroke_width = native.map_or_else(String::new, |style| {
        format!(r#" stroke-width="{}""#, fmt(style.form.stroke_width))
    });
    let mut out = BoundedSvgOutput::new(context.work_meter);
    let root_bounds = root_svg::DiagramBounds::from_view_box(
        layout.viewbox_x,
        layout.viewbox_y,
        layout.total_width,
        layout.total_height,
    );
    let root_spec = root_svg::RootViewportSpec::mermaid(root_bounds, layout.use_max_width)
        .with_max_width(root_svg::RootMaxWidth::SvgNumber(layout.total_width));
    let mut root_chrome = root_svg::RootChrome::new(diagram_id, "eventmodeling");
    root_chrome.aria_labelledby = aria_labelledby.as_deref();
    root_chrome.aria_describedby = aria_describedby.as_deref();
    root_chrome.dom.trailing_newline = false;
    let root_document = context
        .viewport
        .write_open(&mut out, root_spec, root_chrome)?;

    if let Some(title) = acc_title {
        let _ = write!(
            &mut out,
            r#"<title id="chart-title-{diagram_id}">{}</title>"#,
            escape_xml(title)
        );
    }
    if let Some(description) = acc_descr {
        let _ = write!(
            &mut out,
            r#"<desc id="chart-desc-{diagram_id}">{}</desc>"#,
            escape_xml(description)
        );
    }
    out.checkpoint()?;

    out.push_str("<style>");
    style.write_stylesheet(
        &mut XmlTextOutput::new(&mut out),
        CssSelectorDiagramId(diagram_id),
    );
    out.push_str("</style><g/>");
    out.checkpoint()?;

    for swimlane in &layout.swimlanes {
        let _ = write!(
            &mut out,
            r#"<g class="em-swimlane"><rect x="{}" y="{}" rx="{}" width="{}" height="{}" fill="{}" stroke="{}"{stroke_width}></rect>"#,
            fmt(swimlane.x),
            fmt(swimlane.y),
            fmt(lane_radius),
            fmt(swimlane.width),
            fmt(swimlane.height),
            escape_attr_display(&theme.swimlane_background_fill),
            escape_attr_display(&theme.swimlane_background_stroke),
        );
        let _ = write!(
            &mut out,
            r#"<text font-weight="bold" x="{}" y="{}">"#,
            fmt(swimlane.x + 30.0),
            fmt(swimlane.y + heading_baseline),
        );
        out.checkpoint()?;
        escape_xml_into(&mut out, &swimlane.label);
        out.push_str("</text></g>");
        out.checkpoint()?;
    }

    for box_layout in &layout.boxes {
        let _ = write!(
            &mut out,
            r#"<g class="em-box"><rect x="{}" y="{}" rx="{}" width="{}" height="{}" stroke="{}" fill="{}"{stroke_width}></rect><foreignObject x="{}" y="{}" width="{}" height="{}">"#,
            fmt(box_layout.x),
            fmt(box_layout.y),
            fmt(radius),
            fmt(box_layout.width),
            fmt(box_layout.height),
            escape_attr_display(&box_layout.stroke),
            escape_attr_display(&box_layout.fill),
            fmt(box_layout.x + BOX_TEXT_PADDING),
            fmt(box_layout.y + BOX_TEXT_PADDING),
            fmt((box_layout.width - 2.0 * BOX_TEXT_PADDING).max(1.0)),
            fmt((box_layout.height - 2.0 * BOX_TEXT_PADDING).max(1.0)),
        );
        out.push_str(r#"<div xmlns="http://www.w3.org/1999/xhtml" style="display: table; height: 100%; width: 100%;"><span style="display: table-cell; text-align: center; vertical-align: middle;"#);
        if let Some(style) = native {
            let _ = write!(
                out,
                " color: {};",
                style.box_ink(&box_layout.model_entity_type)
            );
        }
        out.push_str(r#"">"#);
        out.checkpoint()?;
        push_box_html_label(&mut out, &prepared.labels, box_layout.index)?;
        out.push_str("</span></div></foreignObject></g>");
        out.checkpoint()?;
    }

    for relation in &layout.relations {
        let _ = write!(
            &mut out,
            r#"<path class="em-relation" fill="none" stroke="{}" stroke-width="{}" marker-end="url(#em-arrowhead-{diagram_id})" d=""#,
            escape_attr_display(&relation.stroke),
            fmt(connector_width),
        );
        if relation.points.len() >= 2 {
            let [x0, y0] = relation.points[0];
            let _ = write!(&mut out, "M{} {}", fmt(x0), fmt(y0));
            for &[x, y] in &relation.points[1..] {
                let _ = write!(&mut out, " L{} {}", fmt(x), fmt(y));
                out.checkpoint()?;
            }
        } else {
            let _ = write!(
                &mut out,
                "M{} {} L{} {}",
                fmt(relation.x1),
                fmt(relation.y1),
                fmt(relation.x2),
                fmt(relation.y2),
            );
        }
        out.push_str(r#""></path>"#);
        out.checkpoint()?;
    }

    let marker_fill = &theme.arrowhead_fill;
    let _ = write!(
        &mut out,
        r#"<defs><marker id="em-arrowhead-{diagram_id}" markerWidth="10" markerHeight="7" refX="10" refY="3.5" orient="auto"><polygon points="0 0, 10 3.5, 0 7" fill=""#,
    );
    escape_attr_into(&mut out, marker_fill);
    out.push_str(r#""></polygon></marker></defs></svg>"#);
    out.push('\n');
    root_document.complete(out.finish()?)
}

fn push_box_html_label(
    out: &mut impl SvgOutput,
    prepared_labels: &EventModelingPreparedLabels,
    index: usize,
) -> Result<()> {
    out.push_str(prepared_labels.box_xhtml(index)?);
    out.checkpoint()
}

#[cfg(test)]
mod tests {
    #[test]
    fn emission_requires_prepared_xhtml() {
        let mut out = String::new();
        let error =
            super::push_box_html_label(&mut out, &super::EventModelingPreparedLabels::default(), 0)
                .expect_err("missing prepared XHTML must fail without rebuilding layout text");
        assert!(matches!(
            error,
            merman_render_core::Error::InvalidModel { .. }
        ));
        assert!(out.is_empty());
    }
}
