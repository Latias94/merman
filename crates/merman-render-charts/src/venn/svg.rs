#[cfg(feature = "rough-svg")]
use std::str::FromStr as _;
use std::{collections::HashMap, fmt::Write as _};

#[cfg(feature = "rough-svg")]
use super::VennCircleLayout;
#[cfg(feature = "rough-svg")]
use merman_markup::theme_color::transparentize;
#[cfg(feature = "rough-svg")]
use merman_model::OperationPhase;
use merman_model::{families::venn::VennDiagramModel, runtime::OperationContext};
#[cfg(any(test, feature = "rough-svg"))]
use merman_render_core::Error;
#[cfg(feature = "rough-svg")]
use merman_render_core::rough_svg::{
    RoughRandomness, controlled, operation_randomness, ops_to_svg_path_d,
};
use merman_render_core::{
    Result,
    number_format::canonical_number as fmt,
    resources::OperationWorkMeter,
    root_svg,
    svg_css::SvgId,
    svg_output::{BoundedSvgOutput, SvgOutput, XmlTextOutput},
    xml::{escape_attr, escape_xml},
};

use super::{
    VENN_TITLE_CLASS, VennAreaLayout, VennDiagramLayout, VennStyle, VennTextNodeLayout,
    rendered_area_label, rendered_text_node_label, theme::VennAreaPaintBinding,
};

/// The host's root projection and operation state for Venn emission.
pub struct VennSvgContext<'a> {
    pub diagram_id: SvgId<'a>,
    pub viewport: root_svg::RootViewportContext<'a>,
    pub work_meter: &'a OperationWorkMeter,
    pub operation: &'a OperationContext,
}

#[cfg(feature = "rough-svg")]
fn rough_randomness(configured_seed: Option<f64>, operation: &OperationContext) -> RoughRandomness {
    operation_randomness(
        operation,
        configured_seed.unwrap_or(0.0),
        "render.venn.roughjs",
    )
}

fn stable_sets_key(sets: &[String]) -> String {
    sets.join("|")
}

fn escape_css_attr(value: &str) -> String {
    escape_attr(value)
}

fn data_sets_attr(sets: &[String]) -> String {
    sets.join("_")
}

#[cfg(feature = "rough-svg")]
fn invalid_rough_options(context: &str, error: impl std::fmt::Display) -> Error {
    Error::InvalidModel {
        message: format!("invalid Venn {context} RoughJS options: {error}"),
    }
}

#[cfg(feature = "rough-svg")]
fn rough_color(value: &str) -> Result<roughr::Srgba> {
    let color = roughr::Color::from_str(value.trim()).map_err(|error| Error::InvalidModel {
        message: format!("invalid Venn RoughJS color `{value}`: {error}"),
    })?;
    Ok(roughr::Srgba::new(
        color.red as f32 / 255.0,
        color.green as f32 / 255.0,
        color.blue as f32 / 255.0,
        color.alpha as f32 / 255.0,
    ))
}

#[cfg(feature = "rough-svg")]
fn parse_stroke_width(value: &str) -> Option<f32> {
    let value = value.trim_start();
    value
        .char_indices()
        .map(|(index, _)| index)
        .chain(std::iter::once(value.len()))
        .filter(|end| *end > 0)
        .rev()
        .find_map(|end| value[..end].parse::<f32>().ok())
        .filter(|value| value.is_finite())
}

#[cfg(feature = "rough-svg")]
fn rough_circle_paths(
    circle: &VennCircleLayout,
    base_color: &str,
    stroke_color: &str,
    stroke_width: f32,
    hachure_angle: f32,
    randomness: &RoughRandomness,
    work_meter: &OperationWorkMeter,
) -> Result<(String, String)> {
    let options = roughr::core::OptionsBuilder::default()
        .randomness(randomness.clone())
        .roughness(0.7)
        .bowing(1.0)
        .fill(rough_color(base_color)?)
        .fill_style(roughr::core::FillStyle::Hachure)
        .fill_weight(2.0)
        .hachure_gap(8.0)
        .hachure_angle(hachure_angle)
        .stroke(rough_color(stroke_color)?)
        .stroke_width(stroke_width)
        .disable_multi_stroke(false)
        .disable_multi_stroke_fill(false)
        .build()
        .map_err(|error| invalid_rough_options("circle", error))?;
    let drawable = controlled::generate(work_meter, OperationPhase::Emit, |control| {
        roughr::generator::Generator::default().circle_with_control::<f64>(
            circle.x,
            circle.y,
            circle.radius * 2.0,
            &Some(options),
            control,
        )
    })?;
    let mut fill_path = None;
    let mut stroke_path = None;
    for set in drawable.sets {
        match set.op_set_type {
            roughr::core::OpSetType::FillPath | roughr::core::OpSetType::FillSketch => {
                fill_path = Some(ops_to_svg_path_d(&set));
            }
            roughr::core::OpSetType::Path => {
                stroke_path = Some(ops_to_svg_path_d(&set));
            }
        }
    }
    match (fill_path, stroke_path) {
        (Some(fill_path), Some(stroke_path)) => Ok((fill_path, stroke_path)),
        _ => Err(Error::InvalidModel {
            message: "Venn RoughJS circle did not produce fill and stroke paths".to_string(),
        }),
    }
}

#[cfg(feature = "rough-svg")]
fn rough_intersection_fill_path(
    path: &str,
    fill: &str,
    randomness: &RoughRandomness,
    work_meter: &OperationWorkMeter,
) -> Result<String> {
    let mut options = roughr::core::OptionsBuilder::default()
        .randomness(randomness.clone())
        .roughness(0.7)
        .bowing(1.0)
        .fill(rough_color(fill)?)
        .fill_style(roughr::core::FillStyle::CrossHatch)
        .fill_weight(2.0)
        .hachure_gap(6.0)
        .hachure_angle(60.0)
        .disable_multi_stroke(false)
        .disable_multi_stroke_fill(false)
        .build()
        .map_err(|error| invalid_rough_options("intersection", error))?;
    options.stroke = None;

    let distance = (1.0 + options.roughness.unwrap_or(1.0) as f64) / 2.0;
    // RoughJS computes the outline even when `stroke: none`, so its PRNG state advances before
    // the cross-hatch fill is generated. The discarded operation is part of seeded parity.
    let fill_path = controlled::generate(work_meter, OperationPhase::Emit, |control| {
        let segments = roughr::points_on_path::normalized_path_with_control(path, control)?;
        let mut polygons = roughr::points_on_path::points_on_normalized_segments_with_control::<f64>(
            &segments,
            Some(1.0),
            Some(distance),
            control,
        )?;
        let _discarded_outline = roughr::renderer::svg_normalized_segments_with_control::<f64>(
            &segments,
            &mut options,
            control,
        )?;
        roughr::renderer::hachure_fill_polygons_with_control(&mut polygons, &mut options, control)
    })?;
    if fill_path.op_set_type != roughr::core::OpSetType::FillSketch {
        return Err(Error::InvalidModel {
            message: "Venn RoughJS intersection did not produce a sketch fill path".to_string(),
        });
    }
    Ok(ops_to_svg_path_d(&fill_path))
}

fn write_area_label(
    out: &mut impl SvgOutput,
    area: &VennAreaLayout,
    font_size: f64,
    text_color: Option<&str>,
) -> Result<()> {
    let text_fill = text_color
        .map(|color| format!(" fill: {};", escape_css_attr(color)))
        .unwrap_or_default();
    let _ = write!(
        out,
        r#"<text class="label" text-anchor="middle" dy=".35em" x="{x}" y="{y}" style="font-size: {font_size}px;{text_fill}"><tspan x="{x}" y="{y}" dy="0.35em">{label}</tspan></text>"#,
        x = fmt(area.text_x),
        y = fmt(area.text_y),
        font_size = fmt(font_size),
        label = escape_xml(rendered_area_label(area)),
    );
    out.checkpoint()
}

fn root_open(
    out: &mut impl SvgOutput,
    layout: &VennDiagramLayout,
    aria_labelledby: Option<&str>,
    aria_describedby: Option<&str>,
    context: &VennSvgContext<'_>,
) -> Result<root_svg::RootDocument> {
    let mut root_chrome = root_svg::RootChrome::new(context.diagram_id, "venn");
    root_chrome.aria_labelledby = aria_labelledby;
    root_chrome.aria_describedby = aria_describedby;
    root_chrome.dom = root_svg::RootDomProfile {
        fixed_height_placement: root_svg::SvgRootFixedHeightPlacement::AfterXmlns,
        fixed_style_placement: root_svg::RootStylePlacement::Tail,
        trailing_newline: false,
        ..root_svg::RootDomProfile::default()
    };
    context.viewport.write_open(
        out,
        root_svg::RootViewportSpec::mermaid(
            root_svg::DiagramBounds::from_view_box(0.0, 0.0, layout.width, layout.height),
            layout.use_max_width,
        ),
        root_chrome,
    )
}

/// Emits the complete Venn document before shared terminal processing.
pub fn render_venn_svg(
    layout: &VennDiagramLayout,
    model: &VennDiagramModel,
    style: &VennStyle,
    diagram_title: Option<&str>,
    context: &VennSvgContext<'_>,
) -> Result<root_svg::RootedSvg> {
    let theme = style.css_binding();
    #[cfg(not(feature = "rough-svg"))]
    if theme.is_hand_drawn {
        return Err(super::missing_rough_svg());
    }
    let diagram_id = context.diagram_id;
    let title = model
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .or_else(|| {
            diagram_title
                .map(str::trim)
                .filter(|title| !title.is_empty())
        });
    let has_acc_title = model
        .acc_title
        .as_deref()
        .is_some_and(|title| !title.trim().is_empty());
    let has_acc_descr = model
        .acc_descr
        .as_deref()
        .is_some_and(|descr| !descr.trim().is_empty());
    let aria_labelledby = has_acc_title.then(|| format!("chart-title-{diagram_id}"));
    let aria_describedby = has_acc_descr.then(|| format!("chart-desc-{diagram_id}"));

    let mut out = BoundedSvgOutput::new(context.work_meter);
    let root_document = root_open(
        &mut out,
        layout,
        aria_labelledby.as_deref(),
        aria_describedby.as_deref(),
        context,
    )?;
    out.checkpoint()?;

    if has_acc_title {
        let _ = write!(
            &mut out,
            r#"<title id="chart-title-{id}">{text}</title>"#,
            id = diagram_id,
            text = escape_xml(model.acc_title.as_deref().unwrap_or_default())
        );
        out.checkpoint()?;
    }
    if has_acc_descr {
        let _ = write!(
            &mut out,
            r#"<desc id="chart-desc-{id}">{text}</desc>"#,
            id = diagram_id,
            text = escape_xml(model.acc_descr.as_deref().unwrap_or_default())
        );
        out.checkpoint()?;
    }

    let title_fill = theme.title_color.as_str();
    let css = style.stylesheet(diagram_id.semantic_str());
    out.push_str("<style>");
    XmlTextOutput::new(&mut out).push_str(&css);
    out.push_str("</style>");
    drop(css);
    out.checkpoint()?;
    out.push_str("<g/>");
    out.checkpoint()?;

    if let Some(title) = title {
        let title_size = style.title_font_size(layout.scale);
        let _ = write!(
            &mut out,
            r#"<text class="{class}" font-size="{font_size}px" text-anchor="middle" dominant-baseline="middle" x="50%" y="{y}" style="fill: {fill};">{text}</text>"#,
            class = VENN_TITLE_CLASS,
            font_size = fmt(title_size),
            y = fmt(title_size),
            fill = escape_attr(title_fill),
            text = escape_xml(title)
        );
        out.checkpoint()?;
    }

    let _ = write!(
        &mut out,
        r#"<g transform="translate(0, {title_height})">"#,
        title_height = fmt(layout.title_height)
    );
    out.checkpoint()?;

    let is_hand_drawn = theme.is_hand_drawn;
    #[cfg(feature = "rough-svg")]
    let hand_drawn_seed = rough_randomness(theme.hand_drawn_seed, context.operation);
    let mut circle_index = 0usize;
    let area_font_size = style.area_font_size(layout.scale);

    for (area, paint) in layout.areas.iter().zip(&theme.areas) {
        if let VennAreaPaintBinding::Circle(paint) = paint {
            let base_color = &paint.fill;
            let fill_opacity = paint.fill_opacity.as_str();
            let stroke_color = paint.stroke.as_str();
            let stroke_width = paint.stroke_width.as_str();
            let text_color = &paint.text;
            let _ = write!(
                &mut out,
                r#"<g class="venn-area venn-circle venn-set-{set_class}" data-venn-sets="{sets}">"#,
                set_class = circle_index % 8,
                sets = escape_attr(&data_sets_attr(&area.sets)),
            );
            out.checkpoint()?;
            if is_hand_drawn {
                #[cfg(feature = "rough-svg")]
                {
                    let sets_key = stable_sets_key(&area.sets);
                    let circle = area.circles.first().ok_or_else(|| Error::InvalidModel {
                        message: format!(
                            "Venn set `{sets_key}` has no circle geometry for hand-drawn rendering"
                        ),
                    })?;
                    let stroke_width_value =
                        parse_stroke_width(stroke_width).ok_or_else(|| Error::InvalidModel {
                            message: format!(
                                "Venn set `{sets_key}` has invalid stroke width `{stroke_width}`"
                            ),
                        })?;
                    let (fill_path, stroke_path) = rough_circle_paths(
                        circle,
                        base_color,
                        stroke_color,
                        stroke_width_value,
                        -41.0 + circle_index as f32 * 60.0,
                        &hand_drawn_seed,
                        context.work_meter,
                    )?;
                    let fill_stroke = transparentize(base_color, 0.7)?;
                    let _ = write!(
                        &mut out,
                        r#"<g><path d="{fill_path}" stroke="{fill_stroke}" stroke-width="2" fill="none"/><path d="{stroke_path}" stroke="{stroke}" stroke-width="{stroke_width}" fill="none"/></g>"#,
                        fill_path = escape_attr(&fill_path),
                        fill_stroke = escape_attr(&fill_stroke),
                        stroke_path = escape_attr(&stroke_path),
                        stroke = escape_attr(stroke_color),
                        stroke_width = fmt(stroke_width_value as f64),
                    );
                    out.checkpoint()?;
                }
            } else {
                let _ = write!(
                    &mut out,
                    r#"<path d="{path}" style="fill: {fill}; fill-opacity: {fill_opacity}; stroke: {stroke}; stroke-width: {stroke_width}; stroke-opacity: 0.95;"/>"#,
                    path = escape_attr(&area.path),
                    fill = escape_css_attr(base_color),
                    fill_opacity = escape_css_attr(fill_opacity),
                    stroke = escape_css_attr(stroke_color),
                    stroke_width = escape_css_attr(stroke_width),
                );
                out.checkpoint()?;
            }
            write_area_label(&mut out, area, area_font_size, Some(text_color.as_str()))?;
            out.push_str("</g>");
            out.checkpoint()?;
            circle_index += 1;
        } else if let VennAreaPaintBinding::Intersection { fill, text, .. } = paint {
            let custom_fill = fill.as_deref();
            let text_color = text.as_deref();
            let _ = write!(
                &mut out,
                r#"<g class="venn-area venn-intersection" data-venn-sets="{sets}">"#,
                sets = escape_attr(&data_sets_attr(&area.sets)),
            );
            out.checkpoint()?;
            if is_hand_drawn {
                #[cfg(feature = "rough-svg")]
                if let Some(fill) = custom_fill {
                    let fill_path = rough_intersection_fill_path(
                        &area.path,
                        fill,
                        &hand_drawn_seed,
                        context.work_meter,
                    )?;
                    let fill_stroke = transparentize(fill, 0.3)?;
                    let _ = write!(
                        &mut out,
                        r#"<g><path d="{fill_path}" stroke="{fill_stroke}" stroke-width="2" fill="none"/></g>"#,
                        fill_path = escape_attr(&fill_path),
                        fill_stroke = escape_attr(&fill_stroke),
                    );
                    out.checkpoint()?;
                } else {
                    let _ = write!(
                        &mut out,
                        r#"<path d="{path}" style="fill-opacity: 0;"/>"#,
                        path = escape_attr(&area.path),
                    );
                    out.checkpoint()?;
                }
            } else {
                let fill = custom_fill.unwrap_or("transparent");
                let fill_opacity = if custom_fill.is_some() { "1" } else { "0" };
                let _ = write!(
                    &mut out,
                    r#"<path d="{path}" style="fill-opacity: {fill_opacity}; fill: {fill};"/>"#,
                    path = escape_attr(&area.path),
                    fill_opacity = fill_opacity,
                    fill = escape_css_attr(fill),
                );
                out.checkpoint()?;
            }
            write_area_label(&mut out, area, area_font_size, text_color)?;
            out.push_str("</g>");
            out.checkpoint()?;
        }
    }

    if !layout.text_areas.is_empty() {
        let mut nodes_by_key: HashMap<String, Vec<&VennTextNodeLayout>> = HashMap::new();
        for node in &layout.text_nodes {
            nodes_by_key
                .entry(stable_sets_key(&node.sets))
                .or_default()
                .push(node);
        }

        out.push_str(r#"<g class="venn-text-nodes">"#);
        out.checkpoint()?;
        for text_area in &layout.text_areas {
            let key = stable_sets_key(&text_area.sets);
            let nodes = nodes_by_key.get(&key).map(Vec::as_slice).unwrap_or(&[]);
            let _ = write!(
                &mut out,
                r#"<g class="venn-text-area" font-size="{font_size}px">"#,
                font_size = fmt(text_area.font_size)
            );
            out.checkpoint()?;
            if layout.use_debug_layout {
                let _ = write!(
                    &mut out,
                    r#"<circle class="venn-text-debug-circle" cx="{cx}" cy="{cy}" r="{r}" fill="none" stroke="purple" stroke-width="{stroke_width}" stroke-dasharray="{dash} {gap}"/>"#,
                    cx = fmt(text_area.center_x),
                    cy = fmt(text_area.center_y),
                    r = fmt(text_area.inner_radius),
                    stroke_width = fmt(1.5 * layout.scale),
                    dash = fmt(6.0 * layout.scale),
                    gap = fmt(4.0 * layout.scale)
                );
                out.checkpoint()?;
                for cell in &text_area.debug_cells {
                    let _ = write!(
                        &mut out,
                        r#"<rect class="venn-text-debug-cell" x="{x}" y="{y}" width="{width}" height="{height}" fill="none" stroke="teal" stroke-width="{stroke_width}" stroke-dasharray="{dash} {gap}"/>"#,
                        x = fmt(cell.x),
                        y = fmt(cell.y),
                        width = fmt(cell.width),
                        height = fmt(cell.height),
                        stroke_width = fmt(layout.scale),
                        dash = fmt(4.0 * layout.scale),
                        gap = fmt(3.0 * layout.scale)
                    );
                    out.checkpoint()?;
                }
            }

            for node in nodes {
                let text_color = theme.text_node_colors.get(&node.id).map(String::as_str);
                let mut span_style = "display: flex; width: 100%; height: 100%; white-space: normal; align-items: center; justify-content: center; text-align: center; overflow-wrap: normal; word-break: normal;".to_string();
                if let Some(text_color) = text_color {
                    span_style.push_str(" color: ");
                    span_style.push_str(text_color);
                    span_style.push(';');
                }
                let label = rendered_text_node_label(node);
                let _ = write!(
                    &mut out,
                    r#"<foreignObject class="venn-text-node-fo" width="{width}" height="{height}" x="{x}" y="{y}" overflow="visible"><span xmlns="http://www.w3.org/1999/xhtml" class="venn-text-node" style="{style}">{label}</span></foreignObject>"#,
                    width = fmt(node.width),
                    height = fmt(node.height),
                    x = fmt(node.x),
                    y = fmt(node.y),
                    style = escape_attr(&span_style),
                    label = escape_xml(label)
                );
                out.checkpoint()?;
            }
            out.push_str("</g>");
            out.checkpoint()?;
        }
        out.push_str("</g>");
        out.checkpoint()?;
    }

    out.push_str("</g></svg>\n");
    root_document.complete(out.finish()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt;
    use std::ops::Range;

    #[cfg(feature = "rough-svg")]
    #[test]
    fn venn_rough_seed_preserves_root_fallback_and_family_stream() {
        use merman_model::runtime::RuntimePolicy;

        let operation = RuntimePolicy::deterministic().begin_operation().unwrap();
        let fallback = operation.derive_nonzero_u64("render.root", 0).get() as f64;
        let stream = operation.derive_u64("render.venn.roughjs", 0);
        for (configured, expected) in [
            (None, fallback),
            (Some(0.0), fallback),
            (Some(-0.0), fallback),
            (Some(-1.0), -1.0),
            (Some(1.75), 1.75),
            (Some(4_294_967_297.0), 4_294_967_297.0),
        ] {
            let randomness = rough_randomness(configured, &operation);
            assert_eq!(randomness.seed().number(), expected);
            assert_eq!(randomness.math_random().initial_seed(), stream);
        }
    }

    #[cfg(feature = "rough-svg")]
    #[test]
    fn venn_controlled_cross_hatch_keeps_invisible_outline_and_following_prng() {
        let path = "M0 0 C0 40 60 40 60 0 Z";
        for seed in [0.0, 1.0, -1.0] {
            let randomness = || {
                roughr::core::RoughRandomness::new(
                    roughr::core::RoughJsSeed::new(seed),
                    roughr::core::RoughMathRandom::new(7),
                )
            };
            let expected_randomness = randomness();
            let actual_randomness = randomness();
            let mut expected_options = roughr::core::OptionsBuilder::default()
                .randomness(expected_randomness.clone())
                .roughness(0.7)
                .bowing(1.0)
                .fill(rough_color("#123456").unwrap())
                .fill_style(roughr::core::FillStyle::CrossHatch)
                .fill_weight(2.0)
                .hachure_gap(6.0)
                .hachure_angle(60.0)
                .disable_multi_stroke(false)
                .disable_multi_stroke_fill(false)
                .build()
                .unwrap();
            expected_options.stroke = None;
            let distance = (1.0 + f64::from(expected_options.roughness.unwrap())) / 2.0;
            let polygons = roughr::points_on_path::points_on_path::<f64>(
                path.into(),
                Some(1.0),
                Some(distance),
            );
            let _discarded = roughr::renderer::svg_path::<f64>(path.into(), &mut expected_options);
            let expected = roughr::renderer::pattern_fill_polygons(polygons, &mut expected_options);
            let meter = OperationWorkMeter::new(
                merman_render_core::resources::RenderResourcePolicy::unbounded_for_trusted_input(),
            );
            let actual =
                rough_intersection_fill_path(path, "#123456", &actual_randomness, &meter).unwrap();
            assert!(
                actual == ops_to_svg_path_d(&expected),
                "cross-hatch SVG differs for seed={seed}"
            );
            assert!(meter.used() > 0);
            let next = |randomness| {
                let options = roughr::core::OptionsBuilder::default()
                    .randomness(randomness)
                    .build()
                    .unwrap();
                roughr::generator::Generator::default()
                    .line::<f64>(1.0, 2.0, 30.0, 40.0, &Some(options))
                    .sets
            };
            assert!(
                next(actual_randomness) == next(expected_randomness),
                "following PRNG differs for seed={seed}"
            );
        }
    }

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
    fn venn_area_label_stops_after_the_first_svg_sink_failure() {
        let mut out = RejectAfterFirstWrite::default();
        let area = VennAreaLayout {
            sets: vec!["A".to_string()],
            size: 1.0,
            label: Some("Alpha".to_string()),
            text_x: 10.0,
            text_y: 20.0,
            text_disjoint: false,
            circles: Vec::new(),
            path: String::new(),
        };

        let error = write_area_label(&mut out, &area, 24.0, Some("#111111"))
            .expect_err("the rejecting sink must stop Venn label emission");

        assert!(matches!(error, Error::InvalidModel { .. }));
        assert_eq!(
            out.write_attempts, 1,
            "Venn label emission must stop at the first failed sink checkpoint"
        );
    }
}
