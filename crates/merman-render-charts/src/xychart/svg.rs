use std::borrow::Cow;
use std::collections::hash_map::Entry;
use std::fmt::Write as _;

use kurbo::{BezPath, PathEl, Point, Rect, RoundedRect, RoundedRectRadii, Shape};
use merman_model::families::xy_chart::{
    XyChartAxisModel, XyChartDiagramRenderModel, XyChartPlotType,
};
use merman_render_core::{
    Result,
    number_format::{canonical_number, canonical_number_with_nonfinite},
    resources::OperationWorkMeter,
    root_svg,
    svg_css::SvgId,
    svg_output::{BoundedSvgOutput, SvgOutput, XmlTextOutput},
    text::{
        DeterministicTextMeasurer, TextMeasurer, TextStyle, svg_title_bbox_vertical_extents_px,
    },
    theme_svg::{data_pattern, elevation as elevation_svg},
    xml::{escape_attr_display, escape_xml},
};
use merman_theme_contract::v2::{Color, Elevation, FamilyTheme, Paint};
use rustc_hash::FxHashMap;

use super::model::{XyChartPathData, XyChartTextData};
use super::{
    XY_CHART_DATA_LABEL_INSET_PX, XyChartDiagramLayout, XyChartDrawableElem, XyChartRectData,
    XyChartStyle, XyChartTextRole, labels::native_bar_data_labels, layout::bar_baseline_value,
    rect_data_labels,
};

#[cfg(feature = "native-compact")]
mod compact;
#[cfg(feature = "native-compact")]
pub use compact::with_xychart_compact_scene;

const BAR_LABEL_RASTER_OUTSET_PX: f64 = 1.0;

/// The host state used to emit the complete XYChart document.
pub struct XyChartSvgContext<'a> {
    pub diagram_id: SvgId<'a>,
    pub viewport: root_svg::RootViewportContext<'a>,
    pub work_meter: &'a OperationWorkMeter,
    pub native_theme: Option<&'a FamilyTheme>,
    pub canvas_background: Option<Color>,
    pub export_backdrop: Option<Color>,
}

fn write_xychart_temporary_group(out: &mut impl SvgOutput) -> Result<()> {
    out.push_str(r#"<g class="mermaid-tmp-group"/>"#);
    out.checkpoint()
}

fn plot_group_index(group_texts: &[String], prefix: &str) -> Option<usize> {
    if group_texts.first().map(String::as_str) != Some("plot") {
        return None;
    }
    group_texts
        .get(1)
        .and_then(|group| group.strip_prefix(prefix))
        .and_then(|index| index.parse().ok())
}

fn bar_surfaces(
    layout: &XyChartDiagramLayout,
) -> impl Iterator<Item = (usize, usize, &XyChartRectData)> {
    layout
        .drawables
        .iter()
        .filter_map(|drawable| match drawable {
            XyChartDrawableElem::Rect { group_texts, data } => {
                Some((plot_group_index(group_texts, "bar-plot-")?, data))
            }
            _ => None,
        })
        .flat_map(|(plot, bars)| {
            bars.iter()
                .enumerate()
                .map(move |(index, bar)| (plot, index, bar))
        })
        .filter(|(_, _, bar)| {
            [bar.x, bar.y, bar.width, bar.height]
                .into_iter()
                .all(f64::is_finite)
                && bar.width > 0.0
                && bar.height > 0.0
        })
}

fn bar_outline(
    bounds: Rect,
    model: &XyChartDiagramRenderModel,
    plot: usize,
    index: usize,
    radius: f64,
) -> BezPath {
    let value = model
        .plots
        .get(plot)
        .and_then(|plot| plot.data.get(index))
        .and_then(|(_, value)| *value);
    let toward_top_or_right = bar_toward_top_or_right(&model.y_axis, value);
    let radii = match (model.orientation == "horizontal", toward_top_or_right) {
        (true, true) => RoundedRectRadii::new(0.0, radius, radius, 0.0),
        (true, false) => RoundedRectRadii::new(radius, 0.0, 0.0, radius),
        (false, true) => RoundedRectRadii::new(radius, radius, 0.0, 0.0),
        (false, false) => RoundedRectRadii::new(0.0, 0.0, radius, radius),
    };
    RoundedRect::from_rect(bounds, radii)
        .path_elements(0.1)
        .filter(|element| !matches!(element, PathEl::CurveTo(a, b, c) if a == b && b == c))
        .collect()
}

fn bar_toward_top_or_right(axis: &XyChartAxisModel, value: Option<f64>) -> bool {
    if let (XyChartAxisModel::Linear { min, max, .. }, Some(value)) = (axis, value) {
        let (start, end) = (min.unwrap_or(0.0), max.unwrap_or(1.0));
        (value >= bar_baseline_value((start, end))) != (start > end)
    } else {
        true
    }
}

struct BarLabelSeat {
    at: Point,
    anchor: &'static str,
    baseline: &'static str,
}

impl BarLabelSeat {
    fn new(bar: &XyChartRectData, horizontal: bool, positive_end: bool, outside: bool) -> Self {
        let inset = if outside {
            -XY_CHART_DATA_LABEL_INSET_PX
        } else {
            XY_CHART_DATA_LABEL_INSET_PX
        };
        if horizontal {
            let x = if positive_end {
                bar.x + bar.width - inset
            } else {
                bar.x + inset
            };
            Self {
                at: Point::new(x, bar.y + bar.height / 2.0),
                anchor: if outside == positive_end {
                    "start"
                } else {
                    "end"
                },
                baseline: "middle",
            }
        } else {
            let y = if positive_end {
                bar.y + inset
            } else {
                bar.y + bar.height - inset
            };
            Self {
                at: Point::new(bar.x + bar.width / 2.0, y),
                anchor: "middle",
                baseline: if outside == positive_end {
                    "auto"
                } else {
                    "hanging"
                },
            }
        }
    }

    fn bounds(&self, text: &str, style: &TextStyle, measurer: &dyn TextMeasurer) -> Option<Rect> {
        let (left, right) = measurer.measure_svg_text_bbox_x_with_ascii_overhang(text, style);
        let center = if self.anchor == "middle" {
            self.at.x
        } else {
            let half = measurer.measure_svg_text_computed_length_px(text, style) / 2.0;
            self.at.x + if self.anchor == "start" { half } else { -half }
        };
        let height = measurer.measure_svg_raw_text_bbox_height_px(text, style);
        let size = style.font_size;
        let (offset, fallback) = match self.baseline {
            "middle" => (
                measurer.measure_svg_raw_text_middle_bbox_y_offset_px(text, style),
                (-height / 2.0, height / 2.0),
            ),
            "hanging" => (
                measurer.measure_svg_raw_text_hanging_bbox_y_offset_px(text, style),
                (-size / 4.0, height.max(size)),
            ),
            _ => {
                let (ascent, descent) = svg_title_bbox_vertical_extents_px(style);
                (
                    measurer.measure_svg_raw_text_bbox_y_offset_px(text, style),
                    (-ascent, descent),
                )
            }
        };
        let (top, bottom) = offset.map_or(fallback, |offset| (offset, offset + height));
        let bounds = Rect::new(
            center - left,
            self.at.y + top,
            center + right,
            self.at.y + bottom,
        )
        .inflate(BAR_LABEL_RASTER_OUTSET_PX, BAR_LABEL_RASTER_OUTSET_PX);
        bounds.is_finite().then_some(bounds)
    }
}

fn write_native_chart_defs(
    out: &mut BoundedSvgOutput<'_>,
    diagram_id: SvgId<'_>,
    theme: &FamilyTheme,
    model: &XyChartDiagramRenderModel,
    layout: &XyChartDiagramLayout,
) -> Result<()> {
    if theme.data.pattern_encoding {
        out.push_str("<defs>");
        for (ordinal, plot) in model.plots.iter().enumerate() {
            if plot.plot_type == XyChartPlotType::Bar {
                let _ = data_pattern(
                    out,
                    &format!("{diagram_id}-xy-series-{ordinal}"),
                    ordinal,
                    theme.data.fill(ordinal),
                    theme.data.fill_ink(ordinal),
                );
                out.checkpoint()?;
            }
        }
        out.push_str("</defs>");
    }

    if theme.elevation != Elevation::Flat {
        let radius = theme.form.chart.bar_radius;
        let mut depth_filters = elevation_svg::DepthFilters::default();
        for (ordinal, (plot, index, bar)) in bar_surfaces(layout).enumerate() {
            let bounds = Rect::new(0.0, 0.0, bar.width, bar.height);
            let silhouette = bar_outline(bounds, model, plot, index, radius);
            let id = format!("{diagram_id}-xy-bar-{ordinal}");
            let _ =
                depth_filters.write_depth(out, &theme.elevation, &id, &silhouette, (bar.x, bar.y));
            out.checkpoint()?;
        }
    }
    out.checkpoint()
}

struct Element {
    tag: &'static str,
    attrs: Vec<(&'static str, String)>,
    children: Vec<usize>,
    escaped_text: Option<String>,
}

impl Element {
    fn attr(&mut self, name: &'static str, value: impl Into<String>) {
        self.attrs.push((name, value.into()));
    }
}

fn node(tag: &'static str) -> Element {
    Element {
        tag,
        attrs: Vec::with_capacity(6),
        children: Vec::with_capacity(2),
        escaped_text: None,
    }
}

enum Node<'a> {
    Element(Element),
    Background(&'a XyChartDiagramLayout),
    Rectangle {
        data: &'a XyChartRectData,
        outline: Option<BezPath>,
        fill: Cow<'a, str>,
        include_x: bool,
        include_y: bool,
        radius: f64,
        wireframe: bool,
    },
    BarLabel {
        text: String,
        seat: BarLabelSeat,
        fill: String,
        size: f64,
    },
    LineMarker {
        center: Point,
        fill: String,
        stroke: &'a str,
    },
    Text {
        data: &'a XyChartTextData,
        size: Option<&'a str>,
        weight: Option<&'a str>,
        family: Option<&'a str>,
    },
    Path {
        data: &'a XyChartPathData,
        gridlines: bool,
    },
}

impl From<Element> for Node<'_> {
    fn from(element: Element) -> Self {
        Self::Element(element)
    }
}

fn line_marker_center(path: &str) -> Option<(f64, f64)> {
    use svgtypes::PathSegment;

    // The layout stores markers as two half-circle arcs. The first chord bisects the circle.
    let mut segments = svgtypes::PathParser::from(path);
    let PathSegment::MoveTo { abs: true, x, y } = segments.next()?.ok()? else {
        return None;
    };
    let PathSegment::EllipticalArc {
        abs: false,
        x: diameter,
        ..
    } = segments.next()?.ok()?
    else {
        return None;
    };
    Some((x + diameter / 2.0, y))
}

fn push_child<'a>(arena: &mut Vec<Node<'a>>, parent: usize, child: impl Into<Node<'a>>) -> usize {
    let id = arena.len();
    arena.push(child.into());
    let Node::Element(group) = &mut arena[parent] else {
        unreachable!("only groups own children");
    };
    group.children.push(id);
    id
}

fn fmt_xy(value: f64) -> impl std::fmt::Display {
    canonical_number_with_nonfinite(if value.is_finite() { value } else { f64::NAN })
}

fn write_attr(out: &mut impl SvgOutput, name: &str, value: impl std::fmt::Display) -> Result<()> {
    let _ = write!(out, r#" {name}="{value}""#);
    out.checkpoint()
}

fn escaped_text(text: &str) -> Cow<'_, str> {
    if !text.contains("]]>")
        && text.bytes().all(|byte| {
            matches!(byte, b'\t' | b'\n' | b'\r' | 0x20..=0x7f)
                && !matches!(byte, b'&' | b'<' | b'"' | b'\'' | b'#')
        })
    {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(escape_xml(text))
    }
}

fn render_node(out: &mut impl SvgOutput, arena: &[Node<'_>], id: usize) -> Result<()> {
    let n = match &arena[id] {
        Node::Element(element) => element,
        Node::Background(layout) => {
            let mut bg = node("rect");
            bg.attr("width", fmt_xy(layout.width).to_string());
            bg.attr("height", fmt_xy(layout.height).to_string());
            bg.attr("class", "background");
            bg.attr("fill", &layout.background_color);
            return render_element(out, arena, &bg);
        }
        Node::Rectangle {
            data,
            outline,
            fill,
            include_x,
            include_y,
            radius,
            wireframe,
        } => {
            let mut shape = if let Some(outline) = outline {
                let mut shape = node("path");
                shape.attr("d", outline.to_svg());
                shape
            } else {
                let mut shape = node("rect");
                if *include_x {
                    shape.attr("x", fmt_xy(data.x).to_string());
                }
                if *include_y {
                    shape.attr("y", fmt_xy(data.y).to_string());
                }
                shape.attr("width", fmt_xy(data.width).to_string());
                shape.attr("height", fmt_xy(data.height).to_string());
                shape
            };
            shape.attr("fill", fill.as_ref());
            shape.attr("stroke", &data.stroke_fill);
            shape.attr("stroke-width", fmt_xy(data.stroke_width).to_string());
            if *radius > 0.0 {
                shape.attr("rx", fmt_xy(*radius).to_string());
            }
            if *wireframe {
                shape.attr("fill-opacity", "0.12");
            }
            return render_element(out, arena, &shape);
        }
        Node::BarLabel {
            text,
            seat,
            fill,
            size,
        } => {
            let mut label = node("text");
            label.attr("x", fmt_xy(seat.at.x).to_string());
            label.attr("y", fmt_xy(seat.at.y).to_string());
            label.attr("text-anchor", seat.anchor);
            label.attr("dominant-baseline", seat.baseline);
            label.attr("fill", fill);
            label.attr("font-size", format!("{}px", fmt_xy(*size)));
            label.escaped_text = Some(escape_xml(text));
            return render_element(out, arena, &label);
        }
        Node::LineMarker {
            center,
            fill,
            stroke,
        } => {
            let mut marker = node("circle");
            marker.attr("cx", fmt_xy(center.x).to_string());
            marker.attr("cy", fmt_xy(center.y).to_string());
            marker.attr("r", "3.2");
            marker.attr("fill", fill);
            marker.attr("stroke", *stroke);
            marker.attr("stroke-width", "1.8");
            return render_element(out, arena, &marker);
        }
        Node::Text {
            data,
            size,
            weight,
            family,
        } => {
            out.push_str("<text");
            out.checkpoint()?;
            write_attr(out, "x", 0)?;
            write_attr(out, "y", 0)?;
            write_attr(out, "fill", escape_attr_display(&data.fill))?;
            if let Some(size) = size {
                write_attr(out, "font-size", escape_attr_display(size))?;
            } else {
                write_attr(out, "font-size", canonical_number(data.font_size))?;
            }
            if let Some(weight) = weight {
                write_attr(out, "font-weight", escape_attr_display(weight))?;
            }
            if let Some(family) = family {
                write_attr(out, "font-family", escape_attr_display(family))?;
            }
            write_attr(
                out,
                "dominant-baseline",
                dominant_baseline(&data.vertical_pos),
            )?;
            write_attr(out, "text-anchor", text_anchor(&data.horizontal_pos))?;
            write_attr(
                out,
                "transform",
                format_args!(
                    "translate({}, {}) rotate({})",
                    fmt_xy(data.x),
                    fmt_xy(data.y),
                    fmt_xy(data.rotation)
                ),
            )?;
            let text = escaped_text(&data.text);
            if text.is_empty() {
                out.push_str("/>");
            } else {
                out.push('>');
                out.checkpoint()?;
                out.push_str(&text);
                out.checkpoint()?;
                out.push_str("</text>");
            }
            return out.checkpoint();
        }
        Node::Path { data, gridlines } => {
            out.push_str("<path");
            out.checkpoint()?;
            write_attr(out, "d", escape_attr_display(&data.path))?;
            write_attr(
                out,
                "fill",
                escape_attr_display(data.fill.as_deref().unwrap_or("none")),
            )?;
            write_attr(out, "stroke", escape_attr_display(&data.stroke_fill))?;
            if *gridlines {
                write_attr(out, "stroke-width", "0.8")?;
                write_attr(out, "stroke-dasharray", "3 3")?;
            } else {
                write_attr(out, "stroke-width", fmt_xy(data.stroke_width))?;
            }
            out.push_str("/>");
            return out.checkpoint();
        }
    };
    render_element(out, arena, n)
}

fn render_element(out: &mut impl SvgOutput, arena: &[Node<'_>], n: &Element) -> Result<()> {
    let _ = write!(out, "<{}", n.tag);
    out.checkpoint()?;
    for (k, v) in &n.attrs {
        let _ = write!(out, r#" {k}="{}""#, escape_attr_display(v));
        out.checkpoint()?;
    }
    if n.children.is_empty() && n.escaped_text.as_deref().unwrap_or("").is_empty() {
        out.push_str("/>");
        out.checkpoint()?;
    } else {
        out.push('>');
        out.checkpoint()?;
        if let Some(text) = &n.escaped_text {
            out.push_str(text);
            out.checkpoint()?;
        }
        for c in &n.children {
            render_node(out, arena, *c)?;
        }
        let _ = write!(out, "</{}>", n.tag);
        out.checkpoint()?;
    }
    Ok(())
}

fn text_anchor(horizontal_pos: &str) -> &'static str {
    match horizontal_pos {
        "left" => "start",
        "right" => "end",
        _ => "middle",
    }
}

fn dominant_baseline(vertical_pos: &str) -> &'static str {
    if vertical_pos == "top" {
        "text-before-edge"
    } else {
        "middle"
    }
}

/// Emits the balanced XYChart SVG before shared canvas and terminal processing.
pub fn render_xychart_svg(
    layout: &XyChartDiagramLayout,
    model: &XyChartDiagramRenderModel,
    style: &XyChartStyle,
    context: &XyChartSvgContext<'_>,
) -> Result<root_svg::RootedSvg> {
    render_xychart_svg_with_measurer(
        layout,
        model,
        style,
        context,
        &DeterministicTextMeasurer::default(),
    )
}

#[doc(hidden)]
pub fn render_xychart_svg_with_measurer(
    layout: &XyChartDiagramLayout,
    model: &XyChartDiagramRenderModel,
    style: &XyChartStyle,
    context: &XyChartSvgContext<'_>,
    measurer: &dyn TextMeasurer,
) -> Result<root_svg::RootedSvg> {
    let typography_theme = &style.typography;
    let native = context.native_theme;
    let diagram_id = context.diagram_id;
    let acc_title = model.acc_title.as_deref().filter(|title| !title.is_empty());
    let acc_descr = model
        .acc_descr
        .as_deref()
        .filter(|description| !description.is_empty());
    let aria_labelledby = acc_title.map(|_| format!("chart-title-{diagram_id}"));
    let aria_describedby = acc_descr.map(|_| format!("chart-desc-{diagram_id}"));
    let (arena, mut view_box) = build_chart_nodes(layout, model, style, context, measurer)?;

    let mut out = BoundedSvgOutput::new(context.work_meter);
    if let Some(theme) = native.filter(|theme| theme.elevation != Elevation::Flat) {
        view_box = bar_surfaces(layout).fold(view_box, |bounds, (_, _, bar)| {
            let bar = Rect::new(bar.x, bar.y, bar.x + bar.width, bar.y + bar.height);
            bounds.union(elevation_svg::bounds(&theme.elevation, bar))
        });
    }
    let root_bounds = root_svg::DiagramBounds::from_view_box(
        view_box.x0,
        view_box.y0,
        view_box.width(),
        view_box.height(),
    );
    let root_spec = root_svg::RootViewportSpec::responsive(root_bounds);
    let mut root_chrome = root_svg::RootChrome::new(diagram_id, "xychart");
    root_chrome.aria_labelledby = aria_labelledby.as_deref();
    root_chrome.aria_describedby = aria_describedby.as_deref();
    root_chrome.dom.style_viewbox_order = root_svg::SvgRootStyleViewBoxOrder::ViewBoxThenStyle;
    root_chrome.dom.trailing_newline = false;
    let root_document = context
        .viewport
        .write_open(&mut out, root_spec, root_chrome)?;
    out.checkpoint()?;

    if let Some(title) = acc_title {
        let _ = write!(
            out,
            r#"<title id="chart-title-{diagram_id}">{}</title>"#,
            escape_xml(title)
        );
        out.checkpoint()?;
    }
    if let Some(description) = acc_descr {
        let _ = write!(
            out,
            r#"<desc id="chart-desc-{diagram_id}">{}</desc>"#,
            escape_xml(description)
        );
        out.checkpoint()?;
    }

    out.push_str("<style>");
    out.checkpoint()?;
    typography_theme
        .common_css()
        .write(&mut XmlTextOutput::new(&mut out), diagram_id.semantic_str())?;
    out.checkpoint()?;
    out.push_str("</style>");
    out.checkpoint()?;
    // Mermaid always includes an empty `<g/>` placeholder after `<style>`.
    out.push_str(r#"<g/>"#);
    out.checkpoint()?;
    if let Some(theme) = native {
        write_native_chart_defs(&mut out, diagram_id, theme, model, layout)?;
    }

    render_node(&mut out, &arena, 0)?;
    write_xychart_temporary_group(&mut out)?;
    out.push_str("</svg>\n");
    root_document.complete(out.finish()?)
}

fn build_chart_nodes<'a>(
    layout: &'a XyChartDiagramLayout,
    model: &XyChartDiagramRenderModel,
    style: &'a XyChartStyle,
    context: &XyChartSvgContext<'_>,
    measurer: &dyn TextMeasurer,
) -> Result<(Vec<Node<'a>>, Rect)> {
    let typography_theme = &style.typography;
    let native = context.native_theme;

    fn ensure_group_path<'a>(
        arena: &mut Vec<Node<'a>>,
        groups_by_path: &mut FxHashMap<(usize, &'a str), usize>,
        group_texts: &'a [String],
    ) -> usize {
        let mut parent = 0usize;
        for seg in group_texts {
            let class = seg.as_str();
            let gid = match groups_by_path.entry((parent, class)) {
                Entry::Occupied(entry) => *entry.get(),
                Entry::Vacant(entry) => {
                    let mut g = node("g");
                    g.attr("class", class);
                    let id = push_child(arena, parent, g);
                    entry.insert(id);
                    id
                }
            };
            parent = gid;
        }
        parent
    }

    let diagram_id = context.diagram_id;
    let data_label_config = if layout.show_data_label {
        Some((
            layout.show_data_label_outside_bar,
            style.data_label_color.as_str(),
        ))
    } else {
        None
    };
    let mut view_box = Rect::new(0.0, 0.0, layout.width, layout.height);
    // Build the `.main` group as an ordered DOM tree, matching Mermaid's D3 `getGroup()` behavior.
    let mut arena = Vec::with_capacity(layout.drawables.len().saturating_mul(4) + 2);
    let mut main = node("g");
    main.attr("class", "main");
    arena.push(main.into());

    // Background rectangle.
    push_child(&mut arena, 0, Node::Background(layout));

    let mut groups_by_path: FxHashMap<(usize, &str), usize> = FxHashMap::with_capacity_and_hasher(
        layout.drawables.len().saturating_mul(2) + 4,
        Default::default(),
    );

    for shape in &layout.drawables {
        match shape {
            XyChartDrawableElem::Rect { group_texts, data } => {
                if data.is_empty() {
                    continue;
                }
                let parent = ensure_group_path(&mut arena, &mut groups_by_path, group_texts);
                let bar_plot_index = plot_group_index(group_texts, "bar-plot-");
                let bar_series = bar_plot_index.and_then(|plot| model.plots.get(plot));
                let horizontal = layout.chart_orientation == "horizontal";

                for (mark_index, r) in data.iter().enumerate() {
                    let missing = bar_series
                        .and_then(|series| series.data.get(mark_index))
                        .is_some_and(|(_, value)| value.is_none());
                    let outline = native.zip(bar_plot_index).and_then(|(theme, plot)| {
                        let radius = theme.form.chart.bar_radius;
                        let bounds = Rect::new(r.x, r.y, r.x + r.width, r.y + r.height);
                        (radius > 0.0
                            && bounds.is_finite()
                            && bounds.width() > 0.0
                            && bounds.height() > 0.0)
                            .then(|| bar_outline(bounds, model, plot, mark_index, radius))
                    });
                    let series = bar_plot_index.or_else(|| {
                        if group_texts.as_slice() == ["legend", "markers"] {
                            style.bar_legend_plots.get(mark_index).copied()
                        } else {
                            None
                        }
                    });
                    let pattern =
                        series.filter(|_| native.is_some_and(|theme| theme.data.pattern_encoding));
                    let fill = if let Some(plot) = pattern {
                        Cow::Owned(format!("url(#{diagram_id}-xy-series-{plot})"))
                    } else {
                        Cow::Borrowed(r.fill.as_str())
                    };
                    let series_theme = native.filter(|_| series.is_some());
                    let radius =
                        series_theme
                            .filter(|_| bar_plot_index.is_none())
                            .map_or(0.0, |theme| {
                                theme
                                    .form
                                    .chart
                                    .bar_radius
                                    .min(r.width / 2.0)
                                    .min(r.height / 2.0)
                            });
                    push_child(
                        &mut arena,
                        parent,
                        Node::Rectangle {
                            data: r,
                            outline,
                            fill,
                            include_x: !missing || !horizontal,
                            include_y: !r.y.is_nan() && (!missing || horizontal),
                            radius,
                            wireframe: series_theme
                                .is_some_and(|theme| theme.form.chart.bar_wireframe),
                        },
                    );
                }

                // Mermaid emits data labels for every rectangle group, including legend markers.
                if let Some((outside_bar, data_label_color)) = data_label_config {
                    let native_fill_ink = native
                        .filter(|_| !outside_bar)
                        .zip(bar_plot_index)
                        .and_then(|(theme, plot)| {
                            let opacity = if theme.form.chart.bar_wireframe {
                                0.12
                            } else {
                                1.0
                            };
                            if let Some(backdrop) = context.export_backdrop {
                                let host_canvas = context.canvas_background.map(Paint::Solid);
                                let canvas = host_canvas.as_ref().unwrap_or(&theme.roles.canvas);
                                if let Some(inks) =
                                    theme.data.fill_inks_for_export(canvas, opacity, backdrop)
                                {
                                    return Some(inks[plot % inks.len()].to_string());
                                }
                                if theme.form.chart.bar_wireframe {
                                    let base = context
                                        .canvas_background
                                        .unwrap_or_else(|| theme.roles.canvas.first_color());
                                    if base.channels()[3] < u8::MAX {
                                        let bg = theme
                                            .data
                                            .fill(plot)
                                            .composite(base.composite(backdrop, 1.0), opacity);
                                        let preferred = theme.roles.text_primary;
                                        let ink = if preferred.contrast(bg) >= 4.5 {
                                            preferred
                                        } else {
                                            let black = Color::rgb(0, 0, 0);
                                            let white = Color::rgb(255, 255, 255);
                                            if white.contrast(bg) > black.contrast(bg) {
                                                white
                                            } else {
                                                black
                                            }
                                        };
                                        return Some(ink.to_string());
                                    }
                                }
                            }
                            (!theme.form.chart.bar_wireframe)
                                .then(|| theme.data.fill_ink(plot).to_string())
                        });
                    let native_series = native.and(bar_series);
                    let labels = if let Some(series) = native_series {
                        context.work_meter.charge_emit_work(series.data.len())?;
                        Some(
                            series
                                .data
                                .iter()
                                .map(|(_, value)| {
                                    value
                                        .map(|number| {
                                            ryu_js::Buffer::new().format(number).to_owned()
                                        })
                                        .unwrap_or_default()
                                })
                                .collect::<Vec<_>>(),
                        )
                    } else {
                        None
                    };
                    let labels = match &labels {
                        Some(labels) => {
                            native_bar_data_labels(data, labels, &layout.chart_orientation)
                        }
                        None => {
                            rect_data_labels(data, &layout.label_data, &layout.chart_orientation)
                        }
                    };
                    let mut bounds_style = native_series.map(|_| TextStyle {
                        font_family: Some(typography_theme.common_css().font_family().to_owned()),
                        ..Default::default()
                    });
                    for item in labels.items {
                        let zero_span =
                            native_series.is_some() && item.is_zero_span_bar(horizontal);
                        let outside = outside_bar || zero_span;
                        let fill = if outside {
                            data_label_color
                        } else {
                            native_fill_ink.as_deref().unwrap_or(data_label_color)
                        };
                        let font_size = if zero_span && labels.font_size == 0.0 {
                            native
                                .expect("native zero-span bar")
                                .typography
                                .base_size_px
                        } else {
                            labels.font_size
                        };
                        let positive_end = native_series.is_none()
                            || bar_toward_top_or_right(&model.y_axis, item.label.parse().ok());
                        let seat = BarLabelSeat::new(item.rect, horizontal, positive_end, outside);
                        if outside
                            && font_size > 0.0
                            && !item.label.is_empty()
                            && let Some(style) = &mut bounds_style
                        {
                            style.font_size = font_size;
                            context.work_meter.charge_emit_work(item.label.len())?;
                            if let Some(bounds) = seat.bounds(item.label, style, measurer) {
                                view_box = view_box.union(bounds);
                            }
                        }
                        push_child(
                            &mut arena,
                            parent,
                            Node::BarLabel {
                                text: item.label.to_owned(),
                                seat,
                                fill: fill.to_owned(),
                                size: font_size,
                            },
                        );
                    }
                }
            }
            XyChartDrawableElem::Text { group_texts, data } => {
                if data.is_empty() {
                    continue;
                }
                let parent = ensure_group_path(&mut arena, &mut groups_by_path, group_texts);
                let role = XyChartTextRole::from_groups(group_texts, &layout.chart_orientation);
                let size = role.map(|role| typography_theme.svg_font_size(role));
                let weight = role.and_then(|role| typography_theme.font_weight(role));
                let family = if role == Some(XyChartTextRole::Title) {
                    typography_theme.native_title_family_css()
                } else {
                    None
                };
                for text in data {
                    push_child(
                        &mut arena,
                        parent,
                        Node::Text {
                            data: text,
                            size,
                            weight,
                            family,
                        },
                    );
                }
            }
            XyChartDrawableElem::Path { group_texts, data } => {
                if data.is_empty() {
                    continue;
                }
                let parent = ensure_group_path(&mut arena, &mut groups_by_path, group_texts);
                let gridlines = native.is_some() && group_texts.as_slice() == ["gridlines"];
                let marker_fill = native
                    .filter(|_| plot_group_index(group_texts, "line-markers-").is_some())
                    .map(|theme| theme.roles.surface_node.to_string());
                for p in data {
                    if let Some(fill) = marker_fill.as_deref()
                        && let Some((cx, cy)) = line_marker_center(&p.path)
                    {
                        push_child(
                            &mut arena,
                            parent,
                            Node::LineMarker {
                                center: Point::new(cx, cy),
                                fill: fill.to_owned(),
                                stroke: p.fill.as_deref().unwrap_or("none"),
                            },
                        );
                        continue;
                    }
                    push_child(&mut arena, parent, Node::Path { data: p, gridlines });
                }
            }
        }
    }

    Ok((arena, view_box))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt;
    use std::ops::Range;

    #[derive(Default)]
    struct RejectAfterWrites {
        allowed_writes: usize,
        write_attempts: usize,
        rejected: bool,
        retained: String,
    }

    impl RejectAfterWrites {
        fn record_write(&mut self, value: &str) -> fmt::Result {
            self.write_attempts += 1;
            if self.write_attempts > self.allowed_writes {
                self.rejected = true;
                return Err(fmt::Error);
            }
            self.retained.push_str(value);
            Ok(())
        }
    }

    impl fmt::Write for RejectAfterWrites {
        fn write_str(&mut self, value: &str) -> fmt::Result {
            self.record_write(value)
        }
    }

    impl SvgOutput for RejectAfterWrites {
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
                Err(merman_render_core::Error::InvalidModel {
                    message: "test SVG sink rejected a write".to_string(),
                })
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn xychart_temporary_group_stops_after_the_first_svg_sink_failure() {
        let mut out = RejectAfterWrites::default();

        let error = write_xychart_temporary_group(&mut out)
            .expect_err("the rejecting sink must stop XYChart temporary-group emission");

        assert!(matches!(
            error,
            merman_render_core::Error::InvalidModel { .. }
        ));
        assert_eq!(
            out.write_attempts, 1,
            "XYChart temporary-group emission must stop at the first failed sink checkpoint"
        );
    }

    #[test]
    fn xychart_node_stops_after_the_first_svg_sink_failure() {
        let data = XyChartTextData {
            text: "Visible & ready".into(),
            x: f64::INFINITY,
            y: 12.0,
            fill: "#123456".into(),
            font_size: 14.0,
            rotation: -90.0,
            vertical_pos: "top".into(),
            horizontal_pos: "right".into(),
        };
        let arena = [Node::Text {
            data: &data,
            size: None,
            weight: None,
            family: None,
        }];
        let mut complete = RejectAfterWrites {
            allowed_writes: usize::MAX,
            ..Default::default()
        };
        render_node(&mut complete, &arena, 0).unwrap();
        assert_eq!(
            complete.as_str(),
            concat!(
                r##"<text x="0" y="0" fill="#123456" font-size="14" "##,
                r#"dominant-baseline="text-before-edge" text-anchor="end" "#,
                r#"transform="translate(NaN, 12) rotate(-90)">Visible &amp; ready</text>"#,
            ),
        );

        for allowed_writes in 0..complete.write_attempts {
            let mut out = RejectAfterWrites {
                allowed_writes,
                ..Default::default()
            };
            assert!(render_node(&mut out, &arena, 0).is_err());
            assert_eq!(out.write_attempts, allowed_writes + 1);
        }
    }
}
