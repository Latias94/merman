use super::*;
use merman_model::families::usecase::{
    UsecaseArrowType, UsecaseJsonInfinity, UsecaseJsonNode, UsecaseNodeKind,
    UsecaseRelationshipType,
};
#[cfg(feature = "layout-layered")]
use merman_render_core::text::literal_label::{
    FlowchartSvgLabelSource, FlowchartSvgWidthMode, flowchart_non_markdown_svg_plain_text,
    flowchart_svg_label_rows_heap_bytes,
};
use merman_render_core::text::{
    WrapMode,
    inline_html::{MermaidMarkdownWordType, svg_markdown_word_style},
    measure_wrapped_markdown_with_inline_styles, measure_xhtml_label_fragment_with_terminal_fonts,
};
use merman_render_core::{
    Error,
    math::{PrepareMathLabelRequest, PreparedMathLabel, PreparedMathOccurrenceId},
};
use std::{cell::Cell, collections::HashSet};

#[derive(Debug)]
pub(super) enum UsecaseHtmlContent {
    Plain(String),
    Formula(Arc<PreparedMathLabel>),
}

impl UsecaseHtmlContent {
    pub(super) fn retained_bytes(&self) -> usize {
        match self {
            Self::Plain(xhtml) => xhtml.capacity(),
            Self::Formula(formula) => formula.retained_bytes(),
        }
    }

    pub(super) fn xhtml(&self) -> &str {
        match self {
            Self::Plain(xhtml) => xhtml,
            Self::Formula(formula) => formula.browser_xhtml(),
        }
    }

    pub(super) fn formula(&self) -> Option<&Arc<PreparedMathLabel>> {
        match self {
            Self::Formula(label) => Some(label),
            Self::Plain(_) => None,
        }
    }
}

#[derive(Debug)]
pub(crate) struct UsecasePreparedHtmlLabel {
    content: UsecaseHtmlContent,
    _retained_text: merman_render_core::resources::PreparedTextRetainedReservation,
}

impl UsecasePreparedHtmlLabel {
    fn new(content: UsecaseHtmlContent, work: &OperationLayoutWorkControl) -> Result<Arc<Self>> {
        let bytes = content
            .retained_bytes()
            .saturating_add(std::mem::size_of::<Self>())
            .saturating_add(2 * std::mem::size_of::<usize>());
        let retained_text = work.reserve_prepared_text_retained_bytes(bytes)?;
        Ok(Arc::new(Self {
            content,
            _retained_text: retained_text,
        }))
    }

    pub(crate) fn xhtml(&self) -> &str {
        self.content.xhtml()
    }

    pub(crate) fn formula(&self) -> Option<&Arc<PreparedMathLabel>> {
        self.content.formula()
    }
}

#[cfg(feature = "layout-layered")]
#[derive(Debug)]
pub(crate) struct UsecasePreparedSvgLabel {
    pub(crate) rows: Vec<Vec<String>>,
    pub(crate) bbox_y: f64,
    _retained: merman_render_core::resources::PreparedTextRetainedReservation,
}

#[cfg(feature = "layout-layered")]
impl UsecasePreparedSvgLabel {
    fn prepare(
        source: &str,
        measurer: &dyn TextMeasurer,
        style: &TextStyle,
        max_width: Option<f64>,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<(Arc<Self>, TextMetrics)> {
        work.charge_adapter(source.len().max(1))?;
        let source = FlowchartSvgLabelSource::new(source);
        let rows = source.wrapped_lines(measurer, style, max_width, true);
        let metrics =
            source.metrics_from_wrapped(measurer, style, &rows, FlowchartSvgWidthMode::Bbox);
        let bbox_y = rows
            .iter()
            .enumerate()
            .filter_map(|(index, row)| {
                let text = flowchart_non_markdown_svg_plain_text(&row.join(" "));
                (!text.trim().is_empty()).then(|| {
                    index as f64 * style.font_size * 1.1
                        + measurer.measure_svg_create_text_bbox_y_offset_px(&text, style)
                })
            })
            .reduce(f64::min)
            .unwrap_or(0.0);
        work.checkpoint()?;
        let bytes = work.checked_add(
            flowchart_svg_label_rows_heap_bytes(&rows),
            std::mem::size_of::<Self>() + 2 * std::mem::size_of::<usize>(),
        )?;
        let retained = work.reserve_prepared_text_retained_bytes(bytes)?;
        Ok((
            Arc::new(Self {
                rows,
                bbox_y,
                _retained: retained,
            }),
            metrics,
        ))
    }
}

fn number(config: &Value, key: &str, fallback: f64) -> f64 {
    configured_number(config, key).unwrap_or(fallback)
}

#[cfg(any(feature = "layout-elk", feature = "layout-shoal"))]
pub fn spacing(config: &Value, key: &str) -> f64 {
    config
        .get(key)
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value >= 0.0)
        .or_else(|| configured_number(config, key))
        .unwrap_or(50.0)
}

fn configured_number(config: &Value, key: &str) -> Option<f64> {
    config
        .get("usecase")
        .and_then(|value| value.get(key))
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value >= 0.0)
}

fn configured_generic_font_size(config: &Value) -> Option<f64> {
    merman_render_core::config::config_f64_css_absolute_px(config, &["themeVariables", "fontSize"])
        .filter(|size| size.is_finite() && *size >= 0.0)
}

pub(super) fn text_style(config: &Value, actor: Option<bool>) -> TextStyle {
    let Some(actor) = actor else {
        return TextStyle {
            font_family: config
                .pointer("/themeVariables/fontFamily")
                .or_else(|| config.get("fontFamily"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            font_size: configured_generic_font_size(config).unwrap_or(16.0),
            ..Default::default()
        };
    };
    let prefix = if actor { "actor" } else { "usecase" };
    let string = |suffix: &str, fallback: &str| {
        config
            .get("usecase")
            .and_then(|value| value.get(format!("{prefix}{suffix}")))
            .and_then(Value::as_str)
            .unwrap_or(fallback)
            .to_owned()
    };
    TextStyle {
        font_family: Some(string("FontFamily", "\"Open Sans\", sans-serif")),
        font_size: number(
            config,
            &format!("{prefix}FontSize"),
            if actor { 14.0 } else { 12.0 },
        ),
        font_weight: Some(string("FontWeight", "normal")),
        font_style: None,
    }
}

fn styles(
    model: &UsecaseDiagramModel,
    classes: &[String],
    inline: &[String],
    mut shape_css: Option<&mut OrderedShapeStyle>,
) -> indexmap::IndexMap<String, String> {
    let mut values = indexmap::IndexMap::new();
    for name in std::iter::once("default").chain(classes.iter().map(String::as_str)) {
        if let Some(definition) = model
            .class_defs
            .iter()
            .find(|definition| definition.id == name)
        {
            apply_inline_styles(&mut values, &definition.styles, shape_css.as_deref_mut());
        }
    }
    apply_inline_styles(&mut values, inline, shape_css);
    values
}

fn apply_inline_styles(
    values: &mut indexmap::IndexMap<String, String>,
    inline: &[String],
    mut shape_css: Option<&mut OrderedShapeStyle>,
) {
    use merman_render_core::mermaid_style::{is_label_style_key, parse_style_declaration};
    for item in inline {
        if let Some(declaration) = parse_style_declaration(item) {
            if let Some(css) = shape_css.as_deref_mut()
                && !is_label_style_key(declaration.property())
            {
                css.push(&declaration);
            }
            values.insert(
                declaration.property_source().to_owned(),
                declaration.source_value().to_owned(),
            );
        }
    }
}

#[derive(Default)]
struct OrderedShapeStyle {
    normal: String,
    important: String,
}

impl OrderedShapeStyle {
    fn push(
        &mut self,
        declaration: &merman_render_core::mermaid_style::ParsedStyleDeclaration<'_>,
    ) {
        use std::fmt::Write as _;
        let css = if declaration.important() {
            &mut self.important
        } else {
            &mut self.normal
        };
        if declaration.property() == "all"
            && let Some(keyword @ ("initial" | "unset" | "inherit")) =
                declaration.analysis().single_ident()
        {
            for (property, initial, inherited) in [
                ("fill", "black", true),
                ("stroke", "none", true),
                ("fill-opacity", "1", true),
                ("stroke-opacity", "1", true),
                ("stroke-width", "1", true),
                ("stroke-dasharray", "none", true),
                ("stroke-dashoffset", "0", true),
                ("stroke-linecap", "butt", true),
                ("stroke-linejoin", "miter", true),
                ("stroke-miterlimit", "4", true),
                ("fill-rule", "nonzero", true),
                ("opacity", "1", false),
                ("display", "inline", false),
                ("visibility", "visible", true),
                ("filter", "none", false),
                ("mask", "none", false),
                ("clip-path", "none", false),
                ("transform", "none", false),
                ("mix-blend-mode", "normal", false),
            ] {
                let value = match keyword {
                    "inherit" => "inherit",
                    "unset" if inherited => "inherit",
                    _ => initial,
                };
                let _ = write!(css, "{property}:{value} !important;");
            }
            return;
        }
        let _ = write!(
            css,
            "{}:{} !important;",
            declaration.property_css(),
            declaration.value()
        );
    }

    fn finish(mut self) -> String {
        // The SVG writer promotes authored styles above its defaults. Grouping them by
        // their original priority preserves the cascade after that promotion.
        self.normal.push_str(&self.important);
        self.normal
    }
}

fn shape_style_for(
    ordered: Option<OrderedShapeStyle>,
    styles: &indexmap::IndexMap<String, String>,
) -> String {
    if let Some(ordered) = ordered {
        return ordered.finish();
    }
    styles
        .iter()
        .filter(|(key, _)| !merman_render_core::mermaid_style::is_label_style_key(key))
        .map(|(key, value)| {
            format!(
                "{key}:{} !important;",
                value.trim_end_matches("!important").trim()
            )
        })
        .collect()
}

fn styled(
    inherited: &TextStyle,
    element_defaults: Option<&TextStyle>,
    styles: &indexmap::IndexMap<String, String>,
    root_font_size: f64,
) -> TextStyle {
    let mut cascade = merman_render_core::mermaid_style::TextStyleCascade::new(
        inherited,
        merman_render_core::mermaid_style::CssFontSizeContext::new(
            inherited.font_size,
            root_font_size,
        ),
    );
    // Role selectors match this element, not its parent. Their defaults compete
    // with source declarations without changing the inherited relative-unit base.
    if let Some(defaults) = element_defaults {
        if let Some(family) = &defaults.font_family {
            cascade.observe("font-family", family, false);
        }
        cascade.observe("font-size", &format!("{}px", defaults.font_size), false);
        if let Some(weight) = &defaults.font_weight {
            cascade.observe("font-weight", weight, false);
        }
        if let Some(style) = &defaults.font_style {
            cascade.observe("font-style", style, false);
        }
    }
    for (key, value) in styles {
        let value = value.trim_end_matches("!important").trim();
        // The writer emits every compiled label declaration as important.
        // Normalize each property without collapsing differently spelled declarations.
        cascade.observe(&key.to_ascii_lowercase(), value, true);
    }
    cascade.finish().into_owned()
}

struct LabelContext<'a> {
    config: &'a merman_model::presentation::PresentationConfig,
    measurer: &'a dyn TextMeasurer,
    math_renderer: Option<&'a (dyn merman_render_core::math::MathRenderer + Send + Sync)>,
    formula_occurrences: (&'static str, &'a Cell<usize>),
    foreground: &'a str,
    styles: &'a indexmap::IndexMap<String, String>,
    root_font_size: f64,
    layered: bool,
    authored_html: bool,
}

impl LabelContext<'_> {
    fn formula_foreground(&self) -> &str {
        self.styles
            .get("color")
            .map(|color| color.trim_end_matches("!important").trim())
            .unwrap_or(self.foreground)
    }
}

fn measure_plain_label(
    source: &str,
    style: &TextStyle,
    measurer: &dyn TextMeasurer,
) -> TextMetrics {
    // Match the writer's source tokenization before decoding each textContent payload.
    // Decoded rows are literal tspan text, not another input to label normalization.
    let lines = merman_render_core::text::DeterministicTextMeasurer::normalized_text_lines(source);
    let mut metrics = TextMetrics {
        width: 0.0,
        height: 0.0,
        line_count: lines.len(),
    };
    let mut vertical_bounds: Option<(f64, f64)> = None;
    for (index, line) in lines.iter().enumerate() {
        let visible = merman_render_core::text::non_markdown_svg_words(line)
            .map(merman_render_core::entities::decode_svg_text_content_entities)
            .collect::<Vec<_>>()
            .join(" ");
        if visible.is_empty() {
            continue;
        }
        metrics.width = metrics
            .width
            .max(measurer.measure_svg_tspan_text_bbox_width_px(&visible, style));
        let top = index as f64 * style.font_size * 1.1
            + measurer.measure_svg_create_text_bbox_y_offset_px(&visible, style);
        let bottom = top + measurer.measure_svg_tspan_text_bbox_height_px(&visible, style);
        vertical_bounds = Some(match vertical_bounds {
            Some((min, max)) => (min.min(top), max.max(bottom)),
            None => (top, bottom),
        });
    }
    metrics.height = vertical_bounds.map_or(0.0, |(top, bottom)| bottom - top);
    metrics
}

fn label(
    text: &str,
    label_type: UsecaseLabelType,
    style: &TextStyle,
    max_width: Option<f64>,
    min_width: f64,
    context: &LabelContext<'_>,
    work: &mut OperationLayoutWorkControl,
) -> Result<UsecaseLabelPlan> {
    let html = context
        .config
        .as_value()
        .get("htmlLabels")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let mode = if html {
        WrapMode::HtmlLike
    } else {
        WrapMode::SvgLike
    };
    // Node `style` describes g.label; edge groups carry no inline font. Source
    // styles then repeat on div/span in HTML or text in SVG, whose words reset
    // inherited weight and style.
    let mut terminal_style = styled(style, None, context.styles, context.root_font_size);
    if html {
        terminal_style = styled(
            &terminal_style,
            None,
            context.styles,
            context.root_font_size,
        );
    } else {
        terminal_style =
            svg_markdown_word_style(&terminal_style, MermaidMarkdownWordType::Normal).into_owned();
    }
    let source = label_source(text, label_type, context.authored_html);
    let source = source.as_ref();
    // The generated NBSP terminal has no automatic space breaks. Authored <br/> remains
    // structural XHTML and is still measured as separate rows with no width constraint.
    let measurement_width = if html
        && label_type == UsecaseLabelType::Markdown
        && merman_render_core::config::config_bool(context.config.as_value(), &["markdownAutoWrap"])
            == Some(false)
    {
        None
    } else {
        max_width
    };
    let math_renderer = context
        .math_renderer
        .filter(|_| merman_render_core::math::contains_delimited_math(source));
    let prepared = if let Some(renderer) = math_renderer.filter(|_| html) {
        let (role, counter) = context.formula_occurrences;
        let index = counter.get();
        counter.set(work.checked_add(index, 1)?);
        let occurrence = PreparedMathOccurrenceId::indexed(
            merman_model::family::DiagramFamilyId::USECASE,
            role,
            index,
        );
        work.prepare_renderer_owned_math_label(
            renderer,
            PrepareMathLabelRequest::flowchart(
                source,
                context.config,
                &terminal_style,
                context.formula_foreground(),
                measurement_width,
                mode,
            )
            .with_text_measurer(context.measurer)
            .with_occurrence_id(&occurrence),
        )?
    } else {
        None
    };
    let html_content = if let Some(formula) = &prepared {
        Some(UsecaseHtmlContent::Formula(Arc::clone(formula)))
    } else if html {
        let math =
            merman_render_core::math::render_math_html_label(source, context.config, math_renderer);
        Some(UsecaseHtmlContent::Plain(match (math, label_type) {
            (Some(content), _) => {
                merman_render_core::math::mark_math_html_native_unavailable(content)
            }
            (None, UsecaseLabelType::Text) if context.authored_html => {
                html_text_label_fragment(source, &mut |units| work.charge_adapter(units))?
            }
            (None, UsecaseLabelType::Text) => format!("<p>{}</p>", source.replace('\n', "<br/>")),
            (None, UsecaseLabelType::Markdown) => {
                merman_render_core::text::mermaid_markdown_to_xhtml_label_fragment(
                    text,
                    merman_render_core::config::config_bool(
                        context.config.as_value(),
                        &["markdownAutoWrap"],
                    )
                    .unwrap_or(true),
                )
            }
        }))
    } else {
        None
    };
    #[cfg(feature = "layout-layered")]
    let (layered_svg, layered_metrics) = if context.layered
        && !html
        && label_type == UsecaseLabelType::Text
        && math_renderer.is_none()
    {
        let (label, metrics) = UsecasePreparedSvgLabel::prepare(
            source,
            context.measurer,
            &terminal_style,
            measurement_width,
            work,
        )?;
        (Some(label), Some(metrics))
    } else {
        (None, None)
    };
    #[cfg(not(feature = "layout-layered"))]
    let layered_metrics: Option<TextMetrics> = None;
    let mut metrics = if let Some(formula) = prepared {
        formula.metrics()
    } else if let Some(metrics) = layered_metrics {
        metrics
    } else {
        merman_render_core::math::math_label_metrics_for_layout(
            merman_render_core::math::MathLabelMetricsRequest {
                measurer: context.measurer,
                raw_label: source,
                style: &terminal_style,
                max_width_px: measurement_width,
                wrap_mode: mode,
                config: context.config,
                math_renderer,
            },
        )
        .unwrap_or_else(|| {
            if let Some(UsecaseHtmlContent::Plain(content)) = html_content.as_ref() {
                measure_xhtml_label_fragment_with_terminal_fonts(
                    context.measurer,
                    content,
                    &terminal_style,
                    measurement_width,
                    // HTML rem uses the document root independently of the role font.
                    16.0,
                )
            } else if label_type == UsecaseLabelType::Markdown {
                measure_wrapped_markdown_with_inline_styles(
                    context.measurer,
                    text,
                    &terminal_style,
                    max_width,
                    mode,
                )
            } else {
                measure_plain_label(source, &terminal_style, context.measurer)
            }
        })
    };
    if context.layered {
        work.checkpoint()?;
    }
    let text_metrics = metrics;
    // labelHelper.withMinWidth also widens the measured box for SVG labels.
    if !text.is_empty() {
        metrics.width = metrics.width.max(min_width);
    }
    Ok(UsecaseLabelPlan {
        text: text.to_owned(),
        label_type,
        text_metrics,
        metrics,
        // HTML emits the g font again; retain it rather than re-emitting the
        // terminal size and applying relative descendant declarations twice.
        style: if html { style.clone() } else { terminal_style },
        max_width,
        html: html_content
            .map(|content| UsecasePreparedHtmlLabel::new(content, work))
            .transpose()?,
        #[cfg(feature = "layout-layered")]
        layered_svg,
        styles: context
            .styles
            .iter()
            .filter(|(key, _)| merman_render_core::mermaid_style::is_label_style_key(key))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    })
}

fn json_display_string(node: &UsecaseJsonNode, value: &str) -> Result<String> {
    node.display_string(value)
        .map(|text| text.into_owned())
        .map_err(|error| Error::InvalidModel {
            message: format!("Invalid Usecase JSON string encoding: {error}"),
        })
}

fn json_scalar_display(
    node: &UsecaseJsonNode,
    value: &Value,
    infinity: Option<&UsecaseJsonInfinity>,
) -> Result<String> {
    if value.is_null() {
        match infinity {
            Some(UsecaseJsonInfinity::Positive) => return Ok("Infinity".into()),
            Some(UsecaseJsonInfinity::Negative) => return Ok("-Infinity".into()),
            None => {}
        }
    }
    Ok(match value {
        Value::String(value) => return json_display_string(node, value),
        Value::Number(number) => number.as_f64().map_or_else(
            || number.to_string(),
            |value| ryu_js::Buffer::new().format(value).to_string(),
        ),
        _ => value.to_string(),
    })
}

fn flatten_json(
    node: &UsecaseJsonNode,
    work: &mut OperationLayoutWorkControl,
) -> Result<Vec<(String, String, String)>> {
    // Iterative traversal bounds stack use for externally constructed render models.
    let mut pending = vec![(&node.value, String::new(), String::new())];
    let mut rows = Vec::new();
    while let Some((value, path, pointer)) = pending.pop() {
        work.charge_adapter(1)?;
        match value {
            Value::Array(values)
                if !values.is_empty()
                    && values
                        .iter()
                        .all(|value| !value.is_array() && !value.is_object()) =>
            {
                for (index, value) in values.iter().enumerate() {
                    work.charge_adapter(1)?;
                    let display = if index == 0 {
                        path.clone()
                    } else {
                        String::new()
                    };
                    let value = json_scalar_display(
                        node,
                        value,
                        node.non_finite_numbers.get(&format!("{pointer}/{index}")),
                    )?;
                    rows.push((display, path.clone(), value));
                }
            }
            Value::Array(values) if !values.is_empty() => {
                for (index, child) in values.iter().enumerate().rev() {
                    pending.push((
                        child,
                        format!("{path}[{index}]"),
                        format!("{pointer}/{index}"),
                    ));
                }
            }
            Value::Object(values) if !values.is_empty() => {
                let keys = node
                    .property_order
                    .get(&pointer)
                    .cloned()
                    .unwrap_or_else(|| values.keys().cloned().collect());
                for key in keys.into_iter().rev() {
                    if let Some(child) = values.get(&key) {
                        // Keep encoded identity for lookup and pointers; only the
                        // final UTF-8 SVG presentation replaces isolated surrogates.
                        let display_key = json_display_string(node, &key)?;
                        let child_path = if path.is_empty() {
                            display_key
                        } else {
                            format!("{path}.{display_key}")
                        };
                        let escaped = key.replace('~', "~0").replace('/', "~1");
                        pending.push((child, child_path, format!("{pointer}/{escaped}")));
                    }
                }
            }
            _ => rows.push((
                path.clone(),
                path,
                json_scalar_display(node, value, node.non_finite_numbers.get(&pointer))?,
            )),
        }
    }
    Ok(rows)
}

fn escaped_markdown(text: &str) -> String {
    let mut escaped = String::new();
    for ch in text.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '*' | '[' | '\\' | ']' | '_' | '`' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            _ => escaped.push(ch),
        }
    }
    escaped
}

struct MeasureInputs<'a> {
    config: &'a PresentationConfig,
    css: &'a UsecaseCssBinding,
    measurer: &'a dyn TextMeasurer,
    math_renderer: Option<&'a (dyn MathRenderer + Send + Sync)>,
}

pub(super) fn measure(
    model: &UsecaseDiagramModel,
    config: &PresentationConfig,
    css: &UsecaseCssBinding,
    measurer: &dyn TextMeasurer,
    math_renderer: Option<&(dyn MathRenderer + Send + Sync)>,
    work: &mut OperationLayoutWorkControl,
    #[cfg(feature = "layout-grid")] grid_labels: Option<&mut super::grid::GridLabels<'_>>,
) -> Result<(Vec<UsecaseNodePlan>, Vec<UsecaseEdgePlan>)> {
    measure_pass(
        model,
        MeasureInputs {
            config,
            css,
            measurer,
            math_renderer,
        },
        work,
        false,
        #[cfg(feature = "layout-grid")]
        grid_labels,
    )
}

#[cfg(feature = "layout-layered")]
pub(super) fn measure_layered(
    model: &UsecaseDiagramModel,
    config: &PresentationConfig,
    css: &UsecaseCssBinding,
    measurer: &dyn TextMeasurer,
    math_renderer: Option<&(dyn MathRenderer + Send + Sync)>,
    work: &mut OperationLayoutWorkControl,
) -> Result<(Vec<UsecaseNodePlan>, Vec<UsecaseEdgePlan>)> {
    measure_pass(
        model,
        MeasureInputs {
            config,
            css,
            measurer,
            math_renderer,
        },
        work,
        true,
        #[cfg(feature = "layout-grid")]
        None,
    )
}

#[cfg(feature = "layout-layered")]
pub(super) fn prepare_layered_boundary_labels(
    model: &UsecaseDiagramModel,
    config: &PresentationConfig,
    css_binding: &UsecaseCssBinding,
    measurer: &dyn TextMeasurer,
    math_renderer: Option<&(dyn MathRenderer + Send + Sync)>,
    nodes: &mut [UsecaseNodePlan],
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    let root_font_size = if config
        .get("htmlLabels")
        .and_then(Value::as_bool)
        .unwrap_or(true)
    {
        16.0
    } else {
        css_binding.root_font.font_size
    };
    let boundaries = nodes.iter_mut().filter(|plan| plan.is_boundary);
    let formula_counter = Cell::new(0);
    for (plan, boundary) in boundaries.zip(&model.boundaries) {
        work.charge_adapter(plan.source_label.len().max(1))?;
        let css = styles(model, &boundary.classes, &boundary.styles, None);
        let style = styled(&css_binding.generic_font, None, &css, root_font_size);
        // The solver reserved the unwrapped plain title. The cluster painter uses a new
        // createText call at its default width and Markdown mode for every title.
        plan.label = label(
            &plan.source_label,
            UsecaseLabelType::Markdown,
            &style,
            Some(200.0),
            0.0,
            &LabelContext {
                config,
                measurer,
                math_renderer,
                formula_occurrences: ("layered-boundary", &formula_counter),
                foreground: css_binding.title.css(),
                styles: &css,
                root_font_size,
                layered: true,
                authored_html: false,
            },
            work,
        )?;
    }
    Ok(())
}

fn measure_pass(
    model: &UsecaseDiagramModel,
    inputs: MeasureInputs<'_>,
    work: &mut OperationLayoutWorkControl,
    layered: bool,
    #[cfg(feature = "layout-grid")] mut grid_labels: Option<&mut super::grid::GridLabels<'_>>,
) -> Result<(Vec<UsecaseNodePlan>, Vec<UsecaseEdgePlan>)> {
    let MeasureInputs {
        config: full_config,
        css: css_binding,
        measurer,
        math_renderer,
    } = inputs;
    let config = full_config.as_value();
    let formula_counter = Cell::new(0);
    let formula_occurrences = ("label", &formula_counter);
    let sanitize =
        |text: &str| merman_markup::sanitize::sanitize_text(text, full_config.as_config());
    let source_text = |text, kind| sanitize_source_label(text, kind, full_config);
    let min_width = number(config, "minNodeWidth", 120.0);
    let wrapping_width = Some(number(config, "wrappingWidth", 120.0));
    let html = config
        .get("htmlLabels")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let canonical = cfg!(feature = "layout-shoal")
        && config.get("layout").and_then(Value::as_str) == Some("shoal");
    let authored_html = shoal_html_labels(full_config);
    let canonical_font = (canonical && !html).then(|| {
        let mut font = css_binding.root_font.clone();
        if css_binding.native_title_font.is_none() {
            let usecase_font = &css_binding.usecase_font;
            if full_config.explicit_config_owns_path("usecase.usecaseFontFamily") {
                font.font_family.clone_from(&usecase_font.font_family);
            }
            if full_config.explicit_config_owns_path("usecase.usecaseFontSize") {
                font.font_size = usecase_font.font_size;
            }
            if full_config.explicit_config_owns_path("usecase.usecaseFontWeight") {
                font.font_weight.clone_from(&usecase_font.font_weight);
            }
        }
        font
    });
    let root_font_size = if html {
        16.0
    } else {
        css_binding.root_font.font_size
    };
    let mut nodes = Vec::new();
    for actor in [true, false] {
        let canonical_node_font = canonical_font.as_ref().filter(|_| !actor);
        for node in model
            .nodes
            .iter()
            .filter(|node| (node.kind == UsecaseNodeKind::Actor) == actor)
        {
            work.charge_adapter(1)?;
            let mut shape_css = css_binding
                .source_css_cascade
                .then(OrderedShapeStyle::default);
            let css = styles(model, &node.classes, &node.styles, shape_css.as_mut());
            let role_font = if actor {
                &css_binding.actor_font
            } else {
                &css_binding.usecase_font
            };
            let (inherited, element_defaults) = if html {
                // HTML emits the computed role font inline on g.label.
                (role_font, None)
            } else if let Some(font) = canonical_node_font {
                (&css_binding.root_font, Some(font))
            } else {
                // Only SVG actor/business groups match a role selector; ordinary
                // SVG labels inherit the root without .nodeLabel/.usecase-label.
                let role_group =
                    actor || (node.business && node.kind == UsecaseNodeKind::UseCaseEllipse);
                (&css_binding.root_font, role_group.then_some(role_font))
            };
            let style = styled(inherited, element_defaults, &css, root_font_size);
            let label_context = LabelContext {
                config: full_config,
                measurer,
                math_renderer,
                formula_occurrences,
                foreground: if actor {
                    css_binding.actor_text.css()
                } else {
                    css_binding.text.css()
                },
                styles: &css,
                root_font_size,
                layered,
                authored_html,
            };
            // Sanitize before escaping or folding stereotypes, as UsecaseDB does.
            let source_label = source_text(&node.label, node.label_type);
            let source_stereotype = node
                .stereotype
                .as_deref()
                .map(|text| source_text(text, UsecaseLabelType::Text));
            let folded_stereotype = !actor
                && (node.kind == UsecaseNodeKind::UseCaseRect || !node.business)
                && source_stereotype
                    .as_ref()
                    .is_some_and(|value| !value.is_empty());
            let folded_text = source_stereotype
                .as_ref()
                .filter(|_| folded_stereotype)
                .map(|stereotype| -> Result<_> {
                    if authored_html && node.label_type == UsecaseLabelType::Text {
                        return Ok(format!("«{stereotype}»<br/>{source_label}"));
                    }
                    let body = if node.label_type == UsecaseLabelType::Text {
                        escaped_markdown(&source_label)
                    } else {
                        source_label.clone()
                    };
                    let stereotype = if authored_html {
                        escaped_markdown(&accessible_html_text(stereotype, |units| {
                            work.charge_adapter(units)
                        })?)
                    } else {
                        escaped_markdown(stereotype)
                    };
                    Ok(format!("«{stereotype}»<br/>{body}"))
                })
                .transpose()?;
            let main = label(
                folded_text.as_deref().unwrap_or(&source_label),
                if folded_stereotype && !authored_html {
                    UsecaseLabelType::Markdown
                } else {
                    node.label_type
                },
                &style,
                wrapping_width,
                if actor { 0.0 } else { min_width },
                &label_context,
                work,
            )?;
            let stereotype = source_stereotype
                .as_ref()
                .filter(|value| !value.is_empty() && !folded_stereotype)
                .map(|value| {
                    // The separate legacy SVG stereotype lacks .actor-label/.usecase-label.
                    let font = if html {
                        role_font
                    } else {
                        canonical_node_font.unwrap_or(&css_binding.root_font)
                    };
                    let stereotype_style = styled(font, None, &css, root_font_size);
                    label(
                        &format!("«{value}»"),
                        UsecaseLabelType::Text,
                        &stereotype_style,
                        wrapping_width,
                        0.0,
                        &label_context,
                        work,
                    )
                })
                .transpose()?;
            let stereo_width = stereotype.as_ref().map_or(0.0, |value| value.metrics.width);
            let stereo_height = stereotype
                .as_ref()
                .map_or(0.0, |value| value.metrics.height);
            let label_width = main.metrics.width.max(stereo_width);
            let separate_stereotype =
                actor || (node.kind == UsecaseNodeKind::UseCaseEllipse && node.business);
            let content_height = main.metrics.height
                + stereo_height
                + if stereotype.is_some() && separate_stereotype {
                    2.0
                } else {
                    0.0
                };
            let ellipse = node.kind == UsecaseNodeKind::UseCaseEllipse;
            let (width, height) = if actor {
                // usecaseActor.ts: one shared 56x72 glyph footprint for all four variants.
                (
                    56.0_f64.max(label_width) + 20.0,
                    72.0 + 8.0 + content_height + 20.0,
                )
            } else if ellipse {
                (label_width + 40.0, content_height + 40.0)
            } else if config.get("look").and_then(Value::as_str).unwrap_or("neo") == "neo" {
                (label_width + 32.0, content_height + 24.0)
            } else {
                (label_width + 40.0, content_height + 20.0)
            };
            #[cfg(feature = "layout-layered")]
            let layered_ellipse = (layered && ellipse).then(|| kurbo::Size::new(width, height));
            // Common Layered measures the whole group. A normal SVG oval's label
            // starts at x=0, so its ink can extend beyond the nominal ellipse.
            let width = if layered && ellipse && !html && !node.business {
                width.max(width / 2.0 + main.text_metrics.width)
            } else {
                width
            };
            nodes.push(UsecaseNodePlan {
                id: node.id.clone(),
                source_style: shape_style_for(shape_css, &css),
                parent: node.parent_id.clone(),
                source_label,
                label: main,
                stereotype,
                folded_stereotype,
                width,
                height,
                is_boundary: false,
                package: false,
                ellipse,
                #[cfg(feature = "layout-layered")]
                layered_ellipse,
                table: None,
                dagre_helper: false,
            });
        }
    }
    let generic = &css_binding.generic_font;
    for note in &model.notes {
        work.charge_adapter(1)?;
        let mut shape_css = css_binding
            .source_css_cascade
            .then(OrderedShapeStyle::default);
        let css = styles(model, &[], &[], shape_css.as_mut());
        let style = styled(generic, None, &css, root_font_size);
        let label_context = LabelContext {
            config: full_config,
            measurer,
            math_renderer,
            formula_occurrences,
            foreground: css_binding.note_text.css(),
            styles: &css,
            root_font_size,
            layered,
            authored_html,
        };
        let main = label(
            &source_text(&note.label, note.label_type),
            note.label_type,
            &style,
            wrapping_width,
            min_width,
            &label_context,
            work,
        )?;
        nodes.push(UsecaseNodePlan {
            id: note.id.clone(),
            source_style: shape_style_for(shape_css, &css),
            parent: None,
            width: main.metrics.width + 20.0,
            height: main.metrics.height + 20.0,
            source_label: main.text.clone(),
            label: main,
            stereotype: None,
            folded_stereotype: false,
            is_boundary: false,
            package: false,
            ellipse: false,
            #[cfg(feature = "layout-layered")]
            layered_ellipse: None,
            table: None,
            dagre_helper: false,
        });
    }
    for node in &model.json_nodes {
        work.charge_adapter(1)?;
        let mut shape_css = css_binding
            .source_css_cascade
            .then(OrderedShapeStyle::default);
        let css = styles(model, &node.classes, &node.styles, shape_css.as_mut());
        let style = styled(generic, None, &css, root_font_size);
        let label_context = LabelContext {
            config: full_config,
            measurer,
            math_renderer,
            formula_occurrences,
            foreground: css_binding.text.css(),
            styles: &css,
            root_font_size,
            layered,
            authored_html: false,
        };
        let main = label(
            &sanitize(&node.id),
            UsecaseLabelType::Text,
            &style,
            wrapping_width,
            min_width,
            &label_context,
            work,
        )?;
        let mut rows = Vec::new();
        let mut key_width: f64 = 16.0;
        let mut value_width: f64 = 16.0;
        for (key, accessible_key, value) in flatten_json(node, work)? {
            work.charge_adapter(1)?;
            let key_label = label(
                &sanitize(&key),
                UsecaseLabelType::Text,
                &style,
                None,
                0.0,
                &label_context,
                work,
            )?;
            let value_label = label(
                &sanitize(&value),
                UsecaseLabelType::Text,
                &style,
                None,
                0.0,
                &label_context,
                work,
            )?;
            key_width = key_width.max(key_label.metrics.width + 16.0);
            value_width = value_width.max(value_label.metrics.width + 16.0);
            let height = key_label.metrics.height.max(value_label.metrics.height) + 8.0;
            rows.push(UsecaseJsonRowPlan {
                key: key_label,
                value: value_label,
                accessible_key: sanitize(&accessible_key),
                height,
            });
        }
        let inner_width = (main.metrics.width + 16.0).max(key_width + value_width);
        value_width += (inner_width - key_width - value_width).max(0.0);
        let title_height = main.metrics.height + 8.0;
        let inner_height = title_height + rows.iter().map(|row| row.height).sum::<f64>();
        let border_width = css
            .get("stroke-width")
            .and_then(|value| value.trim_end_matches("px").parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value >= 0.0)
            .unwrap_or(1.0);
        nodes.push(UsecaseNodePlan {
            id: node.id.clone(),
            source_style: shape_style_for(shape_css, &css),
            parent: None,
            source_label: main.text.clone(),
            label: main,
            stereotype: None,
            folded_stereotype: false,
            width: inner_width + border_width * 2.0,
            height: inner_height + border_width * 2.0,
            is_boundary: false,
            package: false,
            ellipse: false,
            #[cfg(feature = "layout-layered")]
            layered_ellipse: None,
            dagre_helper: false,
            table: Some(UsecaseJsonTablePlan {
                rows,
                key_width,
                value_width,
                title_height,
                border_width,
            }),
        });
    }
    for boundary in &model.boundaries {
        work.charge_adapter(1)?;
        let mut shape_css = css_binding
            .source_css_cascade
            .then(OrderedShapeStyle::default);
        let css = styles(
            model,
            &boundary.classes,
            &boundary.styles,
            shape_css.as_mut(),
        );
        let style = styled(generic, None, &css, root_font_size);
        let label_context = LabelContext {
            config: full_config,
            measurer,
            math_renderer,
            formula_occurrences,
            foreground: css_binding.title.css(),
            styles: &css,
            root_font_size,
            layered,
            authored_html,
        };
        let title_width = if !layered {
            Some(200.0)
        } else if boundary.label_type == UsecaseLabelType::Markdown {
            wrapping_width
        } else {
            None
        };
        let main = label(
            &source_text(&boundary.label, boundary.label_type),
            boundary.label_type,
            &style,
            title_width,
            0.0,
            &label_context,
            work,
        )?;
        nodes.push(UsecaseNodePlan {
            id: boundary.id.clone(),
            source_style: shape_style_for(shape_css, &css),
            parent: None,
            width: main.metrics.width + 20.0,
            height: main.metrics.height + if boundary.package { 50.0 } else { 40.0 },
            source_label: main.text.clone(),
            label: main,
            stereotype: None,
            folded_stereotype: false,
            is_boundary: true,
            package: boundary.package,
            ellipse: false,
            #[cfg(feature = "layout-layered")]
            layered_ellipse: None,
            table: None,
            dagre_helper: false,
        });
    }
    let mut edges = Vec::new();
    for edge in &model.relationships {
        work.charge_adapter(1)?;
        #[cfg(feature = "layout-grid")]
        let edge_slot = edges.len();
        let mut shape_css = css_binding
            .source_css_cascade
            .then(OrderedShapeStyle::default);
        let mut css = styles(model, &edge.classes, &[], shape_css.as_mut());
        // Mermaid selects Neo marker margins from class styles before inline edge styles.
        let source_animated = css
            .iter()
            .any(|(key, value)| key.contains("animation") || value.contains("animation"));
        #[cfg(feature = "layout-layered")]
        let layered_marker_stroke = if layered {
            // Mermaid reads an entire inline stroke declaration for hand-drawn edges,
            // and the first path stroke value (class declarations first) otherwise.
            let inline = edge
                .styles
                .iter()
                .find(|style| style.starts_with("stroke:"));
            let stroke = if css_binding.edge_look == "handDrawn" {
                inline.map(String::as_str)
            } else {
                css.get("stroke")
                    .map(String::as_str)
                    .or_else(|| inline.and_then(|style| style.strip_prefix("stroke:")))
            };
            if let Some(stroke) = stroke {
                work.charge_adapter(stroke.len())?;
            }
            stroke.map(str::to_owned)
        } else {
            None
        };
        apply_inline_styles(&mut css, &edge.styles, shape_css.as_mut());
        let label_context = LabelContext {
            config: full_config,
            measurer,
            math_renderer,
            formula_occurrences,
            foreground: css_binding.text.css(),
            styles: &css,
            root_font_size,
            layered,
            authored_html,
        };
        let (text, kind, start, end, dotted) = match edge.relationship_type {
            UsecaseRelationshipType::Include => (
                Some("«include»"),
                UsecaseLabelType::Text,
                None,
                Some("arrow_point"),
                true,
            ),
            UsecaseRelationshipType::Extend => (
                Some("«extend»"),
                UsecaseLabelType::Text,
                None,
                Some("arrow_point"),
                true,
            ),
            UsecaseRelationshipType::Generalization => {
                (None, UsecaseLabelType::Text, None, Some("extension"), false)
            }
            UsecaseRelationshipType::Association => {
                let (start, end) = match edge.arrow_type {
                    UsecaseArrowType::Point => (None, Some("arrow_point")),
                    UsecaseArrowType::ReversedPoint => (Some("arrow_point"), None),
                    UsecaseArrowType::Circle => (None, Some("arrow_circle")),
                    UsecaseArrowType::ReversedCircle => (Some("arrow_circle"), None),
                    UsecaseArrowType::Cross => (None, Some("arrow_cross")),
                    UsecaseArrowType::ReversedCross => (Some("arrow_cross"), None),
                    UsecaseArrowType::Line => (None, None),
                };
                (
                    edge.label.as_deref().filter(|value| !value.is_empty()),
                    edge.label_type.unwrap_or_default(),
                    start,
                    end,
                    false,
                )
            }
        };
        edges.push(UsecaseEdgePlan {
            source_style: shape_style_for(shape_css, &css),
            #[cfg(feature = "layout-layered")]
            layered_marker_stroke,
            // Mermaid's marker margin decision observes compiled class animation, excluding
            // inline path styles. Prepare that decision alongside the edge's other source facts.
            animated: edge.animate || edge.animation.is_some() || source_animated,
            original_id: None,
            self_loop_node: None,
            dagre_recursive: false,
            id: edge.id.clone(),
            source: edge.source.clone(),
            target: edge.target.clone(),
            label: text
                .map(|text| {
                    #[cfg(feature = "layout-grid")]
                    if let Some(grid_labels) = grid_labels.as_deref_mut() {
                        grid_labels.measure(
                            edge_slot,
                            &source_text(text, kind),
                            kind,
                            label_context.formula_foreground(),
                            work,
                        )?;
                        return Ok(None);
                    }
                    let mut plan = label(
                        &source_text(text, kind),
                        kind,
                        generic,
                        Some(200.0),
                        0.0,
                        &label_context,
                        work,
                    )?;
                    if full_config
                        .as_value()
                        .get("htmlLabels")
                        .and_then(Value::as_bool)
                        == Some(false)
                        && !plan.text.is_empty()
                    {
                        // insertEdgeLabel passes createText's padded background bbox to both
                        // graph providers and the label-aware ELK terminal guard.
                        plan.metrics.width += 4.0;
                        plan.metrics.height += 4.0;
                    }
                    Ok::<_, Error>(Some(plan))
                })
                .transpose()?
                .flatten(),
            minlen: edge.minlen,
            start_marker: start.map(str::to_owned),
            end_marker: end.map(str::to_owned),
            dotted,
            internal: false,
        });
    }
    for note in &model.notes {
        work.charge_adapter(1)?;
        edges.push(UsecaseEdgePlan {
            source_style: String::new(),
            #[cfg(feature = "layout-layered")]
            layered_marker_stroke: None,
            animated: false,
            original_id: None,
            self_loop_node: None,
            dagre_recursive: false,
            id: format!("{}-edge", note.id),
            source: note.id.clone(),
            target: note.target.clone(),
            label: None,
            minlen: 1,
            start_marker: None,
            end_marker: None,
            dotted: true,
            internal: true,
        });
    }
    let ids: HashSet<_> = nodes.iter().map(|node| node.id.as_str()).collect();
    if ids.len() != nodes.len() {
        return Err(Error::InvalidModel {
            message: "duplicate Usecase node id".into(),
        });
    }
    for node in &nodes {
        if let Some(parent) = &node.parent
            && !model
                .boundaries
                .iter()
                .any(|boundary| &boundary.id == parent)
        {
            return Err(Error::InvalidModel {
                message: format!("missing Usecase boundary {parent}"),
            });
        }
    }
    for edge in &edges {
        if !ids.contains(edge.source.as_str()) || !ids.contains(edge.target.as_str()) {
            return Err(Error::InvalidModel {
                message: format!(
                    "missing Usecase edge endpoint: {} -> {}",
                    edge.source, edge.target
                ),
            });
        }
    }
    Ok((nodes, edges))
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::families::usecase::{
        UsecaseActorType, UsecaseBoundary, UsecaseClassDef, UsecaseNode, UsecaseNote,
        UsecaseRelationship,
    };
    use merman_render_core::resources::OperationWorkMeter;
    use merman_render_core::resources::RenderResourcePolicy;
    use merman_render_core::text::DeterministicTextMeasurer;
    use serde_json::json;
    use std::collections::BTreeMap;

    fn model() -> UsecaseDiagramModel {
        UsecaseDiagramModel {
            direction: "LR".into(),
            nodes: Vec::new(),
            boundaries: Vec::new(),
            relationships: Vec::new(),
            notes: Vec::new(),
            json_nodes: Vec::new(),
            class_defs: Vec::new(),
            title: None,
            acc_title: None,
            acc_description: None,
        }
    }

    fn work() -> OperationLayoutWorkControl {
        OperationLayoutWorkControl::new(Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::default(),
        )))
    }

    fn styled_model() -> UsecaseDiagramModel {
        let mut model = model();
        model.class_defs = vec![
            UsecaseClassDef {
                id: "default".into(),
                styles: vec![
                    "fill:#111111".into(),
                    "stroke:#222222".into(),
                    "color:#123456 !important".into(),
                    "font-size:20px".into(),
                ],
            },
            UsecaseClassDef {
                id: "accent".into(),
                styles: vec!["stroke:#333333".into(), "stroke-width:2px".into()],
            },
        ];
        for id in ["A", "B"] {
            model.nodes.push(UsecaseNode {
                id: id.into(),
                label: id.into(),
                label_type: UsecaseLabelType::Text,
                kind: UsecaseNodeKind::UseCaseEllipse,
                actor_type: UsecaseActorType::Normal,
                icon: None,
                parent_id: None,
                business: false,
                stereotype: None,
                classes: vec!["accent".into()],
                styles: vec![
                    "fill:var(--panel) !important".into(),
                    "stroke-width:7px".into(),
                    "fill: red; stroke: blue".into(),
                ],
            });
        }
        model.relationships.push(UsecaseRelationship {
            id: "edge".into(),
            explicit_id: true,
            source: "A".into(),
            target: "B".into(),
            relationship_type: UsecaseRelationshipType::Association,
            arrow_type: UsecaseArrowType::Point,
            label: None,
            label_type: None,
            dotted: false,
            minlen: 1,
            classes: vec!["accent".into()],
            styles: vec!["stroke-width:7px !important".into()],
            animate: false,
            animation: None,
        });
        model
    }

    #[test]
    fn source_styles_are_prepared_for_shapes_boundaries_and_unlabelled_edges() {
        let mut model = styled_model();
        model.nodes[0].parent_id = Some("boundary".into());
        model.boundaries.push(UsecaseBoundary {
            id: "boundary".into(),
            label: "Boundary".into(),
            label_type: UsecaseLabelType::Text,
            members: vec!["A".into()],
            package: true,
            classes: vec!["accent".into()],
            styles: vec!["fill:#444444".into()],
        });
        model.notes.push(UsecaseNote {
            id: "note".into(),
            target: "A".into(),
            label: "Note".into(),
            label_type: UsecaseLabelType::Text,
        });
        model.json_nodes.push(UsecaseJsonNode {
            id: "json".into(),
            value: json!({"key": 1}),
            property_order: BTreeMap::new(),
            string_encoding: None,
            non_finite_numbers: BTreeMap::new(),
            classes: vec!["accent".into()],
            styles: Vec::new(),
        });
        for html in [false, true] {
            let config = json!({"htmlLabels": html});
            let (nodes, edges) = measure(
                &model,
                &crate::test_support::presentation_config(config.clone()),
                &UsecaseCssBinding::new(&config),
                &DeterministicTextMeasurer::default(),
                None,
                &mut work(),
                #[cfg(feature = "layout-grid")]
                None,
            )
            .unwrap();
            let node = nodes.iter().find(|node| node.id == "A").unwrap();
            assert_eq!(
                node.source_style,
                "fill:var(--panel) !important;stroke:#333333 !important;stroke-width:7px !important;"
            );
            assert_eq!(node.label.styles["color"], "#123456 !important");
            assert_eq!(node.label.style.font_size, 20.0);
            assert!(!node.source_style.contains("color:"));
            assert!(!node.source_style.contains("font-size:"));
            let boundary = nodes.iter().find(|node| node.is_boundary).unwrap();
            assert_eq!(
                boundary.source_style,
                "fill:#444444 !important;stroke:#333333 !important;stroke-width:2px !important;"
            );
            assert_eq!(
                nodes
                    .iter()
                    .find(|node| node.id == "note")
                    .unwrap()
                    .source_style,
                "fill:#111111 !important;stroke:#222222 !important;"
            );
            assert_eq!(
                nodes
                    .iter()
                    .find(|node| node.id == "json")
                    .unwrap()
                    .source_style,
                "fill:#111111 !important;stroke:#333333 !important;stroke-width:2px !important;"
            );
            assert!(edges[0].label.is_none());
            assert_eq!(
                edges[0].source_style,
                "fill:#111111 !important;stroke:#333333 !important;stroke-width:7px !important;"
            );
            let note_edge = edges.iter().find(|edge| edge.internal).unwrap();
            assert!(note_edge.source_style.is_empty());
            assert!(note_edge.dotted);
        }
    }

    #[cfg(feature = "layout-dagre")]
    #[test]
    fn self_loop_projection_keeps_original_prepared_style_on_all_segments() {
        let mut model = styled_model();
        model.relationships[0].target = "A".into();
        let config = json!({});
        let css_binding = UsecaseCssBinding::new(&config);
        let mut work = work();
        let (mut nodes, mut edges) = measure(
            &model,
            &crate::test_support::presentation_config(config.clone()),
            &css_binding,
            &DeterministicTextMeasurer::default(),
            None,
            &mut work,
            #[cfg(feature = "layout-grid")]
            None,
        )
        .unwrap();
        let style = edges[0].source_style.clone();
        super::super::dagre::expand_self_loops(
            &mut nodes,
            &mut edges,
            &css_binding.generic_font,
            &mut work,
        )
        .unwrap();
        assert_eq!(edges.len(), 3);
        for edge in &edges {
            assert_eq!(edge.original_id.as_deref(), Some("edge"));
            assert_eq!(edge.self_loop_node.as_deref(), Some("A"));
            assert_eq!(edge.source_style, style);
        }
        let helpers = nodes
            .iter()
            .filter(|node| node.dagre_helper)
            .collect::<Vec<_>>();
        assert_eq!(helpers.len(), 2);
        assert!(helpers.iter().all(|node| node.source_style.is_empty()));
    }

    #[cfg(feature = "layout-dagre")]
    #[test]
    fn parallel_self_loops_keep_the_last_relationship_after_dagre_projection() {
        let mut model = styled_model();
        let mut ordinary = model.relationships[0].clone();
        ordinary.id = "ordinary".into();
        model.relationships[0].target = "A".into();
        let mut second = model.relationships[0].clone();
        second.id = "second".into();
        model.relationships.extend([second, ordinary]);

        let config = json!({"layout":"dagre", "look":"classic", "htmlLabels":false});
        let full_config = crate::test_support::presentation_config(config.clone());
        let css_binding = UsecaseCssBinding::new(&config);
        let mut work = work();
        let (mut nodes, mut edges) = measure(
            &model,
            &full_config,
            &css_binding,
            &DeterministicTextMeasurer::default(),
            None,
            &mut work,
            #[cfg(feature = "layout-grid")]
            None,
        )
        .unwrap();
        super::super::dagre::expand_self_loops(
            &mut nodes,
            &mut edges,
            &css_binding.generic_font,
            &mut work,
        )
        .unwrap();
        assert_eq!(edges.len(), 4);
        assert_eq!(edges[3].id, "ordinary");
        assert!(
            edges[..3]
                .iter()
                .all(|edge| edge.original_id.as_deref() == Some("second"))
        );
    }

    #[test]
    fn json_number_rows_use_javascript_precision_and_exponent_notation() {
        let node = UsecaseJsonNode {
            id: "data".into(),
            value: json!({"values": [9007199254740993_u64, 1e20, 1e21, -0.0, 1e-7, 1e-6]}),
            property_order: BTreeMap::new(),
            string_encoding: None,
            non_finite_numbers: BTreeMap::new(),
            classes: Vec::new(),
            styles: Vec::new(),
        };
        let rows = flatten_json(&node, &mut work()).unwrap();
        assert_eq!(
            rows.iter().map(|row| row.2.as_str()).collect::<Vec<_>>(),
            [
                "9007199254740992",
                "100000000000000000000",
                "1e+21",
                "0",
                "1e-7",
                "0.000001",
            ]
        );
    }

    #[test]
    fn actor_footprint_tracks_font_without_inheriting_box_minimum() {
        let mut model = model();
        model.nodes.push(UsecaseNode {
            id: "a".into(),
            label: "A".into(),
            label_type: UsecaseLabelType::Text,
            kind: UsecaseNodeKind::Actor,
            actor_type: UsecaseActorType::Icon,
            icon: Some("fa:user".into()),
            parent_id: None,
            business: false,
            stereotype: None,
            classes: Vec::new(),
            styles: Vec::new(),
        });
        let measurer = DeterministicTextMeasurer::default();
        let (small, _) = measure(
            &model,
            &crate::test_support::presentation_config(json!({"usecase": {"minNodeWidth": 900}})),
            &UsecaseCssBinding::new(&json!({"usecase": {"minNodeWidth": 900}})),
            &measurer,
            None,
            &mut work(),
            #[cfg(feature = "layout-grid")]
            None,
        )
        .unwrap();
        let (large, _) = measure(
            &model,
            &crate::test_support::presentation_config(json!({"usecase": {"actorFontSize": 40}})),
            &UsecaseCssBinding::new(&json!({"usecase": {"actorFontSize": 40}})),
            &measurer,
            None,
            &mut work(),
            #[cfg(feature = "layout-grid")]
            None,
        )
        .unwrap();
        assert_eq!(small[0].width, 76.0);
        assert!(large[0].height > small[0].height);
    }

    #[test]
    fn json_rows_preserve_nested_source_order_and_empty_containers() {
        let mut model = model();
        model.json_nodes.push(UsecaseJsonNode {
            id: "data".into(),
            value: json!({"a": 1, "z": {"second": [], "first": false}}),
            property_order: BTreeMap::from([
                (String::new(), vec!["z".into(), "a".into()]),
                ("/z".into(), vec!["second".into(), "first".into()]),
            ]),
            string_encoding: None,
            non_finite_numbers: BTreeMap::new(),
            classes: Vec::new(),
            styles: Vec::new(),
        });
        let (nodes, _) = measure(
            &model,
            &crate::test_support::presentation_config(json!({})),
            &UsecaseCssBinding::new(&json!({})),
            &DeterministicTextMeasurer::default(),
            None,
            &mut work(),
            #[cfg(feature = "layout-grid")]
            None,
        )
        .unwrap();
        let table = nodes[0].table.as_ref().unwrap();
        assert_eq!(
            table
                .rows
                .iter()
                .map(|row| (row.accessible_key.as_str(), row.value.text.as_str()))
                .collect::<Vec<_>>(),
            [("z.second", "[]"), ("z.first", "false"), ("a", "1")]
        );
        assert!(nodes[0].width >= table.key_width + table.value_width);
        assert!(nodes[0].height > table.rows.iter().map(|row| row.height).sum::<f64>());
    }

    #[test]
    fn scalar_json_arrays_share_their_accessible_key() {
        let node = UsecaseJsonNode {
            id: "data".into(),
            value: json!({"roles": ["admin", "viewer"]}),
            property_order: BTreeMap::new(),
            string_encoding: None,
            non_finite_numbers: BTreeMap::new(),
            classes: Vec::new(),
            styles: Vec::new(),
        };
        assert_eq!(
            flatten_json(&node, &mut work()).unwrap(),
            [
                ("roles".into(), "roles".into(), "admin".into()),
                ("".into(), "roles".into(), "viewer".into()),
            ]
        );
    }
    #[test]
    fn json_infinities_retain_sign_in_scalar_arrays_and_nested_rows() {
        let node = UsecaseJsonNode {
            id: "data".into(),
            value: json!({"a/b": [null, null, null, "1e309"], "nested": [{"~key": null}], "null": null}),
            property_order: BTreeMap::new(),
            string_encoding: None,
            non_finite_numbers: BTreeMap::from([
                ("/a~1b/0".into(), UsecaseJsonInfinity::Positive),
                ("/a~1b/1".into(), UsecaseJsonInfinity::Negative),
                ("/nested/0/~0key".into(), UsecaseJsonInfinity::Negative),
            ]),
            classes: Vec::new(),
            styles: Vec::new(),
        };
        let rows = flatten_json(&node, &mut work()).unwrap();
        assert_eq!(
            rows.iter().map(|row| row.2.as_str()).collect::<Vec<_>>(),
            [
                "Infinity",
                "-Infinity",
                "null",
                "1e309",
                "-Infinity",
                "null"
            ]
        );
    }
}
