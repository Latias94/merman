use merman_model::families::packet::PacketDiagramModel;
use merman_render_core::{
    Bounds, Result,
    entities::decode_mermaid_entities_for_render_text,
    mermaid_style::{CssFontSizeContext, resolve_mermaid_font_size_px},
    number_format::{canonical_number as fmt, canonicalize_number},
    resources::OperationWorkMeter,
    root_svg::{
        DiagramBounds, RootChrome, RootViewportContext, RootViewportSpec, RootedSvg,
        SvgRootStyleViewBoxOrder,
    },
    svg_css::{
        MermaidBaseCss, SvgDiagramIdValue, SvgId, escape_css_identifier,
        write_mermaid_base_css_prefix,
    },
    svg_output::{BoundedSvgOutput, SvgOutput, XmlTextOutput},
    xml::{escape_attr_into, escape_xml, escape_xml_raw_into},
};

use super::{
    PacketBlockLayout, PacketDiagramLayout, PacketStyle, config::PacketBitOrder, terminal_title,
};

/// Emits the complete Packet SVG, before host canvas and terminal SVG admission.
pub fn render_packet_svg(
    layout: &PacketDiagramLayout,
    model: &PacketDiagramModel,
    style: &PacketStyle,
    diagram_title: Option<&str>,
    diagram_id: SvgId<'_>,
    root_viewport: &RootViewportContext<'_>,
    work_meter: &OperationWorkMeter,
) -> Result<RootedSvg> {
    let bounds = layout.bounds.clone().unwrap_or(Bounds {
        min_x: 0.0,
        min_y: 0.0,
        max_x: layout.width.max(1.0),
        max_y: layout.height.max(1.0),
    });
    let vb_min_x = bounds.min_x;
    let vb_min_y = bounds.min_y;
    let vb_w = (bounds.max_x - bounds.min_x).max(1.0);
    let vb_h = (bounds.max_y - bounds.min_y).max(1.0);

    let mut out = BoundedSvgOutput::new(work_meter);
    let aria_labelledby = model
        .acc_title
        .as_deref()
        .map(|_| format!("chart-title-{diagram_id}"));
    let aria_describedby = model
        .acc_descr
        .as_deref()
        .map(|_| format!("chart-desc-{diagram_id}"));
    let root_bounds = DiagramBounds::from_view_box(vb_min_x, vb_min_y, vb_w, vb_h);
    let root_spec = RootViewportSpec::mermaid(root_bounds, style.use_max_width());
    let mut root_chrome = RootChrome::new(diagram_id, "packet");
    root_chrome.aria_labelledby = aria_labelledby.as_deref();
    root_chrome.aria_describedby = aria_describedby.as_deref();
    root_chrome.dom.style_viewbox_order = SvgRootStyleViewBoxOrder::ViewBoxThenStyle;
    root_chrome.dom.trailing_newline = false;
    let root_document = root_viewport.write_open(&mut out, root_spec, root_chrome)?;

    write_svg_contents(&mut out, layout, model, style, diagram_title, diagram_id)?;
    out.push_str("</svg>\n");
    root_document.complete(out.finish()?)
}

fn write_packet_css(
    out: &mut impl SvgOutput,
    diagram_id: &str,
    packet_style: &PacketStyle,
) -> Result<()> {
    // Keep `:root` last (matches upstream Mermaid packet SVG baselines).
    let id = escape_css_identifier(diagram_id);
    let font = &packet_style.font_family_css;
    let style = &packet_style.css_binding;
    let start_byte_fill = style.start_byte_color.as_ref();
    let end_byte_fill = style.end_byte_color.as_ref();
    let label_fill = style.label_color.as_ref();
    let title_fill = style.title_color.as_ref();
    let font_size_css = format!("{}px", packet_style.root_font_size_px);
    let native_typography = packet_style.native_typography.as_deref();
    let (text_color, line_color, error_bkg, error_text) =
        native_typography.map_or(("#333", "#333333", "#552222", "#552222"), |native| {
            (
                native.text_color.as_str(),
                native.line_color.as_str(),
                native.error_bkg.as_str(),
                native.error_text.as_str(),
            )
        });
    write_mermaid_base_css_prefix(
        out,
        &id,
        MermaidBaseCss {
            font_family: font,
            font_size_css: &font_size_css,
            normal_edge_stroke_width_css: "1px",
            text_color,
            line_color,
            error_bkg,
            error_text,
        },
    )?;
    let _ = write!(
        out,
        r#"#{} .packetByte{{font-size:{};}}#{} .packetByte.start{{fill:{};}}#{} .packetByte.end{{fill:{};}}#{} .packetLabel{{fill:{};font-size:{};}}#{} .packetTitle{{fill:{};font-size:{};}}#{} .packetBlock{{stroke:{};stroke-width:{};fill:{};}}"#,
        id,
        style.byte_font_size,
        id,
        start_byte_fill,
        id,
        end_byte_fill,
        id,
        label_fill,
        style.label_font_size,
        id,
        title_fill,
        style.title_font_size,
        id,
        style.block_stroke_color,
        style.block_stroke_width,
        style.block_fill_color
    );
    out.checkpoint()?;
    if let Some(native) = native_typography {
        let byte_font = native.byte_font_family.as_deref().unwrap_or(font);
        let title_font = native.title_font_family.as_deref().unwrap_or(font);
        let _ = write!(
            out,
            "#{id} .packetByte{{font-family:{byte_font};}}\
             #{id} .packetLabel{{font-weight:{};}}\
             #{id} .packetTitle{{font-family:{title_font};font-weight:{};}}",
            native.label_weight, native.title_weight,
        );
        out.checkpoint()?;
    }
    let _ = write!(out, r#"#{} :root{{--mermaid-font-family:{};}}"#, id, font);
    out.checkpoint()?;

    Ok(())
}

fn write_svg_contents(
    out: &mut impl SvgOutput,
    layout: &PacketDiagramLayout,
    model: &PacketDiagramModel,
    style: &PacketStyle,
    diagram_title: Option<&str>,
    diagram_id: impl SvgDiagramIdValue,
) -> Result<()> {
    if let Some(t) = model.acc_title.as_deref() {
        let _ = write!(
            out,
            r#"<title id="chart-title-{id}">{text}</title>"#,
            id = diagram_id,
            text = escape_xml(t)
        );
        out.checkpoint()?;
    }
    if let Some(d) = model.acc_descr.as_deref() {
        let _ = write!(
            out,
            r#"<desc id="chart-desc-{id}">{text}</desc>"#,
            id = diagram_id,
            text = escape_xml(d)
        );
        out.checkpoint()?;
    }

    out.push_str("<style>");
    write_packet_css(
        &mut XmlTextOutput::new(out),
        diagram_id.semantic_value(),
        style,
    )?;
    out.push_str("</style>");
    out.push_str(r#"<g/>"#);
    out.checkpoint()?;

    let label_font_size = resolve_mermaid_font_size_px(
        &style.css_binding.label_font_size,
        CssFontSizeContext::uniform(style.root_font_size_px),
    )
    .unwrap_or(style.root_font_size_px);
    for word in &layout.words {
        out.push_str("<g>");
        out.checkpoint()?;
        for b in &word.blocks {
            let _ = write!(
                out,
                r#"<rect x="{x}" y="{y}" width="{w}" height="{h}" class="packetBlock"/>"#,
                x = fmt(b.x),
                y = fmt(b.y),
                w = positive_svg_length(b.width),
                h = fmt(b.height)
            );
            write_packet_label(out, b, label_font_size)?;

            if !layout.show_bits {
                out.checkpoint()?;
                continue;
            }
            let (leading_bit, trailing_bit) = match style.bit_order {
                PacketBitOrder::Ascending => (b.start, b.end),
                PacketBitOrder::Descending => (b.end, b.start),
            };
            let is_single_block = b.end - b.start + 1.0 == 1.0;
            let bit_number_y = b.y - 2.0;
            let start_x = if is_single_block {
                b.x + b.width / 2.0
            } else {
                b.x
            };
            let start_anchor = if is_single_block { "middle" } else { "start" };
            let _ = write!(
                out,
                r#"<text x="{x}" y="{y}" class="packetByte start" dominant-baseline="auto" text-anchor="{anchor}">{text}</text>"#,
                x = fmt(start_x),
                y = fmt(bit_number_y),
                anchor = start_anchor,
                text = ryu_js::Buffer::new().format(leading_bit)
            );
            if !is_single_block {
                let _ = write!(
                    out,
                    r#"<text x="{x}" y="{y}" class="packetByte end" dominant-baseline="auto" text-anchor="end">{text}</text>"#,
                    x = fmt(b.x + b.width),
                    y = fmt(bit_number_y),
                    text = ryu_js::Buffer::new().format(trailing_bit)
                );
            }
            out.checkpoint()?;
        }
        out.push_str("</g>");
        out.checkpoint()?;
    }

    let terminal_title = terminal_title(model, diagram_title);
    let total_row_height = layout.row_height + layout.padding_y;
    let title_y = layout.height - total_row_height / 2.0;
    match terminal_title {
        Some(title) => {
            let _ = write!(
                out,
                r#"<text x="{x}" y="{y}" dominant-baseline="middle" text-anchor="middle" class="packetTitle">{text}</text>"#,
                x = fmt(layout.width / 2.0),
                y = fmt(title_y),
                text = escape_xml(title)
            );
        }
        None => {
            let _ = write!(
                out,
                r#"<text x="{x}" y="{y}" dominant-baseline="middle" text-anchor="middle" class="packetTitle"/>"#,
                x = fmt(layout.width / 2.0),
                y = fmt(title_y),
            );
        }
    }
    out.checkpoint()
}

fn write_packet_label(
    out: &mut impl SvgOutput,
    block: &PacketBlockLayout,
    font_size: f64,
) -> Result<()> {
    out.observe_scanned_work(block.label.len())?;
    let label = decode_mermaid_entities_for_render_text(&block.label);
    let fitted = fit_packet_label(&label, block.width, font_size);
    let (x, y) = if fitted.is_some() {
        // The field viewport keeps glyph overhang inside the block even with a fallback font.
        let _ = write!(
            out,
            r#"<svg x="{}" y="{}" width="{}" height="{}" overflow="hidden">"#,
            fmt(block.x),
            fmt(block.y),
            positive_svg_length(block.width),
            fmt(block.height),
        );
        (block.width / 2.0, block.height / 2.0)
    } else {
        (block.x + block.width / 2.0, block.y + block.height / 2.0)
    };
    let _ = write!(
        out,
        r#"<text x="{}" y="{}" class="packetLabel" dominant-baseline="middle" text-anchor="middle""#,
        fmt(x),
        fmt(y),
    );
    if let Some(fitted) = &fitted {
        let _ = write!(
            out,
            r#" textLength="{}" lengthAdjust="spacingAndGlyphs""#,
            positive_svg_length(fitted.length),
        );
        out.push_str(r#" role="img" aria-label=""#);
        escape_attr_into(out, &label);
        out.push('"');
    }
    out.push('>');
    if let Some(fitted) = &fitted {
        escape_xml_raw_into(out, fitted.prefix);
        out.push('…');
    } else {
        escape_xml_raw_into(out, &label);
    }
    out.push_str("</text>");
    if fitted.is_some() {
        out.push_str("</svg>");
    }
    out.checkpoint()
}

struct FittedPacketLabel<'a> {
    length: f64,
    prefix: &'a str,
}

fn fit_packet_label(label: &str, width: f64, font_size: f64) -> Option<FittedPacketLabel<'_>> {
    let estimate = label.chars().map(label_character_advance_em).sum::<f64>() * font_size;
    let inset = (width / 4.0).min(1.0);
    let available = width - 2.0 * inset;
    // Keep Mermaid's short field labels. Abbreviate when a label would need more than
    // twofold compression to fit the field and contains enough text to abbreviate.
    if estimate <= 2.0 * available || label.chars().take(4).count() < 4 {
        return None;
    }

    // Reserve an ellipsis and abbreviate when fitting the full text would more than halve it.
    let mut length = font_size;
    let mut end = 0;
    for (index, ch) in label.char_indices() {
        let advance = label_character_advance_em(ch) * font_size;
        if length + advance > available {
            break;
        }
        length += advance;
        end = index + ch.len_utf8();
    }
    Some(FittedPacketLabel {
        length: length.min(available),
        prefix: label[..end].trim_end(),
    })
}

// Packet has no host font metrics. The estimate chooses which labels need SVG fitting.
fn label_character_advance_em(ch: char) -> f64 {
    match ch {
        ' ' | '\t' | '\n' | '\r' | 'i' | 'l' | 'I' | 'j' | '.' | ',' | ':' | ';' | '!' | '|' => {
            0.32
        }
        'M' | 'W' | 'm' | 'w' | '@' | '%' => 0.95,
        'A'..='Z' => 0.7,
        _ if ch.is_ascii() => 0.6,
        _ => 1.0,
    }
}

fn positive_svg_length(value: f64) -> f64 {
    let rounded = canonicalize_number(value);
    // Preserve positive fractional extents even below the formatter's zero tolerance.
    if rounded == 0.0 { value } else { rounded }
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::presentation::PresentationConfig;
    use merman_model::resources::{InputResourcePolicy, ResourceProfile};
    use merman_model::{MermaidConfig, OperationControl};
    use serde_json::{Value, json};

    fn presentation_config(value: Value) -> PresentationConfig {
        PresentationConfig::from_config_controlled(
            MermaidConfig::from_value(value),
            &InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput),
            &OperationControl::new(),
        )
        .unwrap()
        .unwrap()
    }

    #[test]
    fn packet_wrap_preserves_svg_geometry_and_decoded_labels() {
        use crate::packet::layout_packet_diagram_typed;
        use merman_model::family::DiagramFamilyId;
        use merman_render_core::resources::RenderResourcePolicy;
        use sha2::{Digest, Sha256};

        let model = serde_json::from_value(json!({
            "packet": [
                [{ "start": 0, "end": 31, "bits": 31, "label": "é & wrap" }],
                [{ "start": 32, "end": 63, "bits": 31, "label": "é & wrap" }],
                [{ "start": 64, "end": 64, "bits": 0, "label": "é & wrap" }]
            ]
        }))
        .unwrap();
        let config = presentation_config(json!({ "packet": { "bitWidth": 64 } }));
        let layout = layout_packet_diagram_typed(&model, None, &config).unwrap();
        let style = PacketStyle::resolve(None, &config);
        let id = SvgId::new("wrap").unwrap();
        let viewport = RootViewportContext::new(DiagramFamilyId::PACKET, id);
        let svg = render_packet_svg(
            &layout,
            &model,
            &style,
            None,
            id,
            &viewport,
            &OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input()),
        )
        .unwrap();
        let digest: String = Sha256::digest(svg.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(
            digest,
            "9c9704c49b077e63818d45f4e01b927867e2621145e91b4ab7fe24b53c37ff0e"
        );
        let svg = roxmltree::Document::parse(svg.as_str()).unwrap();
        let labels: Vec<_> = svg
            .descendants()
            .filter(|node| node.attribute("class") == Some("packetLabel"))
            .map(|node| (node.attribute("x"), node.attribute("y"), node.text()))
            .collect();
        assert_eq!(
            labels,
            [
                (Some("1022.5"), Some("31"), Some("é & wrap")),
                (Some("1022.5"), Some("78"), Some("é & wrap")),
                (Some("30.5"), Some("125"), Some("é & wrap")),
            ]
        );
    }

    #[test]
    fn packet_css_honors_mermaid_packet_theme_variables() {
        let config = presentation_config(json!({
            "themeVariables": { "packet": {
                "byteFontSize": "11px",
                "startByteColor": "#111111",
                "endByteColor": "#222222",
                "labelColor": "#333333",
                "labelFontSize": "13px",
                "titleColor": "#444444",
                "titleFontSize": "15px",
                "blockStrokeColor": "#555555",
                "blockStrokeWidth": 2,
                "blockFillColor": "#666666"
            } }
        }));
        let typography_theme = PacketStyle::resolve(None, &config);
        let mut css = String::new();
        write_packet_css(&mut css, "pkt", &typography_theme).expect("write Packet CSS");

        assert!(css.contains("#pkt .packetByte{font-size:11px;}"));
        assert!(css.contains("#pkt .packetByte.start{fill:#111111;}"));
        assert!(css.contains("#pkt .packetByte.end{fill:#222222;}"));
        assert!(css.contains("#pkt .packetLabel{fill:#333333;font-size:13px;}"));
        assert!(css.contains("#pkt .packetTitle{fill:#444444;font-size:15px;}"));
        assert!(css.contains("#pkt .packetBlock{stroke:#555555;stroke-width:2;fill:#666666;}"));
    }
}
