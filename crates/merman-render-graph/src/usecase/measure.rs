use super::{
    source_style::{OrderedShapeStyle, PreparedSourceStyle, check_style_allocation},
    *,
};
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
    mermaid_style::parse_css_absolute_length_px,
};
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
};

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
    content: Option<UsecaseHtmlContent>,
    _retained_text: merman_render_core::resources::PreparedTextRetainedReservation,
}

impl UsecasePreparedHtmlLabel {
    fn new(
        content: Option<UsecaseHtmlContent>,
        style_bytes: usize,
        work: &OperationLayoutWorkControl,
    ) -> Result<Option<Arc<Self>>> {
        if content.is_none() && style_bytes == 0 {
            return Ok(None);
        }
        let bytes = work.checked_add(
            content
                .as_ref()
                .map_or(0, UsecaseHtmlContent::retained_bytes),
            style_bytes,
        )?;
        let bytes = work.checked_add(bytes, size_of::<Self>() + 2 * size_of::<usize>())?;
        let retained_text = work.reserve_prepared_text_retained_bytes(bytes)?;
        Ok(Some(Arc::new(Self {
            content,
            _retained_text: retained_text,
        })))
    }

    pub(crate) fn xhtml(&self) -> &str {
        self.content.as_ref().map_or("", UsecaseHtmlContent::xhtml)
    }

    pub(crate) fn formula(&self) -> Option<&Arc<PreparedMathLabel>> {
        self.content.as_ref().and_then(UsecaseHtmlContent::formula)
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

fn number(
    config: &(impl merman_render_core::config::ConfigLookup + ?Sized),
    key: &str,
    fallback: f64,
) -> f64 {
    configured_number(config, key).unwrap_or(fallback)
}

#[cfg(any(feature = "layout-elk", feature = "layout-shoal"))]
pub fn spacing(
    config: &(impl merman_render_core::config::ConfigLookup + ?Sized),
    key: &str,
) -> f64 {
    use merman_render_core::config::json_f64;

    config
        .get(key)
        .and_then(json_f64)
        .filter(|value| *value >= 0.0)
        .or_else(|| {
            config
                .get("usecase")?
                .get(key)
                .and_then(json_f64)
                .filter(|value| *value >= 0.0)
        })
        .unwrap_or(50.0)
}

fn configured_number(
    config: &(impl merman_render_core::config::ConfigLookup + ?Sized),
    key: &str,
) -> Option<f64> {
    config
        .get("usecase")
        .and_then(|value| value.get(key))
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value >= 0.0)
}

fn configured_generic_font_size(
    config: &(impl merman_render_core::config::ConfigLookup + ?Sized),
) -> Option<f64> {
    merman_render_core::config::config_f64_css_absolute_px(config, &["themeVariables", "fontSize"])
        .filter(|size| size.is_finite() && *size >= 0.0)
}

pub(super) fn text_style(
    config: &(impl merman_render_core::config::ConfigLookup + ?Sized),
    actor: Option<bool>,
) -> TextStyle {
    let Some(actor) = actor else {
        return TextStyle {
            font_family: merman_render_core::config::value_at(
                config,
                &["themeVariables", "fontFamily"],
            )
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

type StyleValues<'a> = indexmap::IndexMap<&'a str, &'a str>;

pub(super) struct ModelIndices<'a> {
    model: &'a UsecaseDiagramModel,
    class_defs: HashMap<&'a str, &'a [String]>,
    boundary_ids: HashSet<&'a str>,
}

impl<'a> ModelIndices<'a> {
    pub(super) fn new(
        model: &'a UsecaseDiagramModel,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Self> {
        work.checkpoint()?;
        work.charge_adapter(work.checked_add(model.class_defs.len(), model.boundaries.len())?)?;
        let mut class_defs = HashMap::new();
        check_style_allocation(class_defs.try_reserve(model.class_defs.len()), work)?;
        for definition in &model.class_defs {
            work.charge_adapter(definition.id.len().div_ceil(16))?;
            class_defs
                .entry(definition.id.as_str())
                .or_insert(definition.styles.as_slice());
        }
        let mut boundary_ids = HashSet::new();
        check_style_allocation(boundary_ids.try_reserve(model.boundaries.len()), work)?;
        for boundary in &model.boundaries {
            work.charge_adapter(boundary.id.len().div_ceil(16))?;
            boundary_ids.insert(boundary.id.as_str());
        }
        Ok(Self {
            model,
            class_defs,
            boundary_ids,
        })
    }
}

fn styles<'a>(
    indices: &ModelIndices<'a>,
    classes: &[String],
    inline: &'a [String],
    mut shape_css: Option<&mut OrderedShapeStyle<'a>>,
    work: &mut OperationLayoutWorkControl,
) -> Result<StyleValues<'a>> {
    let mut values = StyleValues::new();
    for name in std::iter::once("default").chain(classes.iter().map(String::as_str)) {
        work.charge_adapter(1 + name.len().div_ceil(16))?;
        if let Some(&declarations) = indices.class_defs.get(name) {
            apply_inline_styles(&mut values, declarations, shape_css.as_deref_mut(), work)?;
        }
    }
    apply_inline_styles(&mut values, inline, shape_css, work)?;
    Ok(values)
}

fn apply_inline_styles<'a>(
    values: &mut StyleValues<'a>,
    inline: &'a [String],
    mut shape_css: Option<&mut OrderedShapeStyle<'a>>,
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    use merman_render_core::mermaid_style::{is_label_style_key, parse_style_declaration};
    for item in inline {
        work.charge_adapter(1 + item.len().div_ceil(64))?;
        if let Some(declaration) = parse_style_declaration(item) {
            let property = declaration.property_source();
            if let Some(css) = shape_css.as_deref_mut()
                && !is_label_style_key(declaration.property())
            {
                css.push(&declaration, work)?;
            }
            if values.len() == values.capacity() && !values.contains_key(property) {
                check_style_allocation(values.try_reserve(1), work)?;
            }
            values.insert(property, declaration.source_value());
        }
    }
    Ok(())
}

fn shape_style_for(
    ordered: Option<OrderedShapeStyle<'_>>,
    styles: &StyleValues<'_>,
    work: &OperationLayoutWorkControl,
) -> Result<PreparedSourceStyle> {
    if let Some(ordered) = ordered {
        return ordered.finish(work);
    }
    const SUFFIX: &str = " !important;";
    let declarations = styles
        .iter()
        .filter(|(key, _)| !merman_render_core::mermaid_style::is_label_style_key(key))
        .map(|(key, value)| (*key, value.trim_end_matches("!important").trim()));
    let bytes = declarations.clone().try_fold(0, |bytes, (key, value)| {
        let declaration = work.checked_add(key.len(), value.len())?;
        work.checked_add(bytes, work.checked_add(declaration, 1 + SUFFIX.len())?)
    })?;
    if bytes == 0 {
        return Ok(PreparedSourceStyle::unmetered(String::new()));
    }
    let owner = size_of::<merman_render_core::resources::PreparedTextRetainedReservation>()
        + 2 * size_of::<usize>();
    let retained = work.reserve_prepared_text_retained_bytes(work.checked_add(bytes, owner)?)?;
    let mut css = String::new();
    check_style_allocation(css.try_reserve_exact(bytes), work)?;
    for (key, value) in declarations {
        css.push_str(key);
        css.push(':');
        css.push_str(value);
        css.push_str(SUFFIX);
    }
    Ok(PreparedSourceStyle {
        css,
        retained: Some(Arc::new(retained)),
    })
}

fn edge_stroke_geometry(style: &str, default_width: f64) -> (f64, bool) {
    use merman_render_core::mermaid_style::{
        CssCascadedValue, CssDeclarationWinner, visit_parsed_style_declarations,
    };

    let mut width_decl = None;
    let mut dash = None;
    visit_parsed_style_declarations(style, |declaration| {
        if declaration.property() == "stroke-width"
            && declaration
                .analysis()
                .absolute_length_or_number_px()
                .is_none()
            && !matches!(
                declaration.analysis().single_ident(),
                Some("initial" | "inherit" | "unset" | "revert")
            )
        {
            return;
        }
        CssDeclarationWinner::observe(&mut width_decl, "stroke-width", &declaration);
        CssDeclarationWinner::observe(&mut dash, "stroke-dasharray", &declaration);
    });
    let width = match width_decl.map(|winner| winner.value(true)) {
        Some(CssCascadedValue::Specified(value)) => {
            parse_css_absolute_length_px(value).unwrap_or(default_width)
        }
        Some(CssCascadedValue::Initial) => 1.0,
        Some(CssCascadedValue::Inherited | CssCascadedValue::Unresolved) | None => default_width,
    };
    (width.max(0.0), dash.is_none())
}

fn styled(
    inherited: &TextStyle,
    element_defaults: Option<&TextStyle>,
    styles: &StyleValues<'_>,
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
    styles: &'a StyleValues<'a>,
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
        && merman_render_core::config::config_bool(context.config, &["markdownAutoWrap"])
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
                    merman_render_core::config::config_bool(context.config, &["markdownAutoWrap"])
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
    let label_styles = context
        .styles
        .iter()
        .filter(|(key, _)| merman_render_core::mermaid_style::is_label_style_key(key));
    let paint_style = if html { style } else { &terminal_style };
    let font_bytes = [
        &paint_style.font_family,
        &paint_style.font_weight,
        &paint_style.font_style,
    ]
    .into_iter()
    .flatten()
    .try_fold(0, |bytes, value| work.checked_add(bytes, value.capacity()))?;
    let entry_bytes = size_of::<(usize, String, String)>();
    let index_bucket_bytes = size_of::<usize>() + size_of::<u8>();
    let (count, style_bytes) = label_styles.clone().try_fold(
        (0, font_bytes),
        |(count, bytes), (key, value)| -> Result<_> {
            let strings = work.checked_add(key.len(), value.len())?;
            let entry = work.checked_add(strings, entry_bytes + 4 * index_bucket_bytes)?;
            Ok((work.checked_add(count, 1)?, work.checked_add(bytes, entry)?))
        },
    )?;
    let index_control_bytes = if count == 0 { 0 } else { 16 };
    let style_bytes = work.checked_add(style_bytes, index_control_bytes)?;
    let prepared_label = UsecasePreparedHtmlLabel::new(html_content, style_bytes, work)?;
    let mut styles = indexmap::IndexMap::new();
    check_style_allocation(styles.try_reserve_exact(count), work)?;
    styles.extend(label_styles.map(|(&key, &value)| (key.to_owned(), value.to_owned())));
    Ok(UsecaseLabelPlan {
        text: text.to_owned(),
        label_type,
        text_metrics,
        metrics,
        // HTML emits the g font again; retain it rather than re-emitting the
        // terminal size and applying relative descendant declarations twice.
        style: if html { style.clone() } else { terminal_style },
        max_width,
        html: prepared_label,
        #[cfg(feature = "layout-layered")]
        layered_svg,
        styles,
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
    let indices = ModelIndices::new(model, work)?;
    measure_pass(
        &indices,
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
    indices: &ModelIndices<'_>,
    config: &PresentationConfig,
    css: &UsecaseCssBinding,
    measurer: &dyn TextMeasurer,
    math_renderer: Option<&(dyn MathRenderer + Send + Sync)>,
    work: &mut OperationLayoutWorkControl,
) -> Result<(Vec<UsecaseNodePlan>, Vec<UsecaseEdgePlan>)> {
    measure_pass(
        indices,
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
    indices: &ModelIndices<'_>,
    config: &PresentationConfig,
    css_binding: &UsecaseCssBinding,
    measurer: &dyn TextMeasurer,
    math_renderer: Option<&(dyn MathRenderer + Send + Sync)>,
    nodes: &mut [UsecaseNodePlan],
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    work.checkpoint()?;
    if indices.model.boundaries.is_empty() {
        return Ok(());
    }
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
    for (index, (plan, boundary)) in boundaries.zip(&indices.model.boundaries).enumerate() {
        if index.is_multiple_of(128) {
            work.checkpoint()?;
        }
        work.charge_adapter(plan.source_label.len().max(1))?;
        let css = styles(indices, &boundary.classes, &boundary.styles, None, work)?;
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
    indices: &ModelIndices<'_>,
    inputs: MeasureInputs<'_>,
    work: &mut OperationLayoutWorkControl,
    layered: bool,
    #[cfg(feature = "layout-grid")] mut grid_labels: Option<&mut super::grid::GridLabels<'_>>,
) -> Result<(Vec<UsecaseNodePlan>, Vec<UsecaseEdgePlan>)> {
    let model = indices.model;
    let MeasureInputs {
        config: full_config,
        css: css_binding,
        measurer,
        math_renderer,
    } = inputs;
    let config = full_config;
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
    let node_count = work.checked_add(
        work.checked_add(model.nodes.len(), model.notes.len())?,
        work.checked_add(model.json_nodes.len(), model.boundaries.len())?,
    )?;
    work.charge_adapter(node_count)?;
    let mut nodes = Vec::new();
    check_style_allocation(nodes.try_reserve(node_count), work)?;
    for actor in [true, false] {
        let canonical_node_font = canonical_font.as_ref().filter(|_| !actor);
        for (index, node) in model.nodes.iter().enumerate() {
            if index.is_multiple_of(128) {
                work.checkpoint()?;
            }
            if (node.kind == UsecaseNodeKind::Actor) != actor {
                continue;
            }
            work.charge_adapter(1)?;
            let mut shape_css = css_binding
                .source_css_cascade
                .then(OrderedShapeStyle::default);
            let css = styles(
                indices,
                &node.classes,
                &node.styles,
                shape_css.as_mut(),
                work,
            )?;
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
            #[cfg(feature = "layout-shoal")]
            let stroke_width = shape_css
                .as_ref()
                .map_or(2.0, |style| style.stroke_width_or(2.0));
            let source_style = shape_style_for(shape_css, &css, work)?;
            nodes.push(UsecaseNodePlan {
                id: node.id.clone(),
                source_style: source_style.css,
                _source_style_retained: source_style.retained,
                #[cfg(feature = "layout-shoal")]
                stroke_width,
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
        let css = styles(indices, &[], &[], shape_css.as_mut(), work)?;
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
        let source_style = shape_style_for(shape_css, &css, work)?;
        nodes.push(UsecaseNodePlan {
            id: note.id.clone(),
            source_style: source_style.css,
            _source_style_retained: source_style.retained,
            #[cfg(feature = "layout-shoal")]
            stroke_width: 1.3,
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
        let css = styles(
            indices,
            &node.classes,
            &node.styles,
            shape_css.as_mut(),
            work,
        )?;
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
        let border_width = shape_css.as_ref().map_or_else(
            || {
                css.get("stroke-width")
                    .and_then(|value| parse_css_absolute_length_px(value))
                    .unwrap_or(1.0)
            },
            OrderedShapeStyle::stroke_width,
        );
        let source_style = shape_style_for(shape_css, &css, work)?;
        nodes.push(UsecaseNodePlan {
            id: node.id.clone(),
            source_style: source_style.css,
            _source_style_retained: source_style.retained,
            #[cfg(feature = "layout-shoal")]
            stroke_width: border_width,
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
            indices,
            &boundary.classes,
            &boundary.styles,
            shape_css.as_mut(),
            work,
        )?;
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
        #[cfg(feature = "layout-shoal")]
        let stroke_width = shape_css
            .as_ref()
            .map_or(1.0, OrderedShapeStyle::stroke_width);
        let source_style = shape_style_for(shape_css, &css, work)?;
        nodes.push(UsecaseNodePlan {
            id: boundary.id.clone(),
            source_style: source_style.css,
            _source_style_retained: source_style.retained,
            #[cfg(feature = "layout-shoal")]
            stroke_width,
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
    let edge_count = work.checked_add(model.relationships.len(), model.notes.len())?;
    work.charge_adapter(edge_count)?;
    let mut edges = Vec::new();
    check_style_allocation(edges.try_reserve(edge_count), work)?;
    for edge in &model.relationships {
        work.charge_adapter(1)?;
        #[cfg(feature = "layout-grid")]
        let edge_slot = edges.len();
        let mut shape_css = css_binding
            .source_css_cascade
            .then(OrderedShapeStyle::default);
        let mut css = styles(indices, &edge.classes, &[], shape_css.as_mut(), work)?;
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
                    .copied()
                    .or_else(|| inline.and_then(|style| style.strip_prefix("stroke:")))
            };
            if let Some(stroke) = stroke {
                work.charge_adapter(stroke.len())?;
            }
            stroke.map(str::to_owned)
        } else {
            None
        };
        apply_inline_styles(&mut css, &edge.styles, shape_css.as_mut(), work)?;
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
        let source_style = shape_style_for(shape_css, &css, work)?;
        let animated = edge.animate || edge.animation.is_some() || source_animated;
        let (stroke_width, default_dash) = if css_binding.source_css_cascade {
            work.charge_adapter(source_style.css.len().div_ceil(16))?;
            edge_stroke_geometry(&source_style.css, css_binding.connector_width)
        } else {
            (css_binding.connector_width, true)
        };
        edges.push(UsecaseEdgePlan {
            source_style: source_style.css,
            _source_style_retained: source_style.retained,
            stroke_width,
            solid_marker_stem: dotted && !animated && default_dash && stroke_width > 0.0,
            #[cfg(feature = "layout-layered")]
            layered_marker_stroke,
            // Mermaid's marker margin decision observes compiled class animation, excluding
            // inline path styles. Prepare that decision alongside the edge's other source facts.
            animated,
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
                    if full_config.get("htmlLabels").and_then(Value::as_bool) == Some(false)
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
            _source_style_retained: None,
            stroke_width: css_binding.connector_width,
            solid_marker_stem: false,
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
    let mut ids = HashSet::new();
    check_style_allocation(ids.try_reserve(nodes.len()), work)?;
    for (index, node) in nodes.iter().enumerate() {
        if index.is_multiple_of(128) {
            work.checkpoint()?;
        }
        work.charge_adapter(1 + node.id.len().div_ceil(16))?;
        if !ids.insert(node.id.as_str()) {
            return Err(Error::InvalidModel {
                message: "duplicate Usecase node id".into(),
            });
        }
    }
    for (index, node) in nodes.iter().enumerate() {
        if index.is_multiple_of(128) {
            work.checkpoint()?;
        }
        work.charge_adapter(1)?;
        if let Some(parent) = &node.parent {
            work.charge_adapter(parent.len().div_ceil(16))?;
            if !indices.boundary_ids.contains(parent.as_str()) {
                return Err(Error::InvalidModel {
                    message: format!("missing Usecase boundary {parent}"),
                });
            }
        }
    }
    for (index, edge) in edges.iter().enumerate() {
        if index.is_multiple_of(128) {
            work.checkpoint()?;
        }
        work.charge_adapter(1 + edge.source.len().div_ceil(16) + edge.target.len().div_ceil(16))?;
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
        model.class_defs.push(UsecaseClassDef {
            id: "accent".into(),
            styles: vec!["stroke:#ff0000".into()],
        });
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

    #[test]
    fn unused_class_definitions_consume_preparation_work() {
        use merman_render_core::resources::ResourceLimitId;

        let mut model = model();
        model.class_defs = (0..32)
            .map(|index| UsecaseClassDef {
                id: format!("unused-{index}"),
                styles: Vec::new(),
            })
            .collect();
        let policy = RenderResourcePolicy::constrained()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 16)
            .unwrap();
        let meter = Arc::new(OperationWorkMeter::new(policy));
        assert!(matches!(
            measure_native_styles(&model, &meter),
            Err(Error::ResourceLimitExceeded(limit))
                if limit.limit == ResourceLimitId::MaxLayoutWorkUnits.as_str()
        ));
    }

    #[test]
    fn usecase_parent_must_name_a_boundary() {
        let mut model = styled_model();
        model.nodes[0].parent_id = Some("B".into());
        let meter = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::default()));
        assert!(matches!(
            measure_native_styles(&model, &meter),
            Err(Error::InvalidModel { message }) if message == "missing Usecase boundary B"
        ));
    }

    fn shared_style_model(declarations: Vec<String>) -> UsecaseDiagramModel {
        let mut model = styled_model();
        model.class_defs.truncate(1);
        model.class_defs[0].styles = declarations;
        model.relationships.clear();
        for node in &mut model.nodes {
            node.classes.clear();
            node.styles.clear();
        }
        model
    }

    fn measure_native_styles(
        model: &UsecaseDiagramModel,
        meter: &Arc<OperationWorkMeter>,
    ) -> Result<Vec<UsecaseNodePlan>> {
        measure_source_styles(model, meter, true)
    }

    fn measure_source_styles(
        model: &UsecaseDiagramModel,
        meter: &Arc<OperationWorkMeter>,
        source_css_cascade: bool,
    ) -> Result<Vec<UsecaseNodePlan>> {
        let config = json!({"htmlLabels": false});
        let mut css = UsecaseCssBinding::new(&config);
        css.source_css_cascade = source_css_cascade;
        measure(
            model,
            &crate::test_support::presentation_config(config),
            &css,
            &DeterministicTextMeasurer::default(),
            None,
            &mut OperationLayoutWorkControl::new(Arc::clone(meter)),
            #[cfg(feature = "layout-grid")]
            None,
        )
        .map(|(nodes, _)| nodes)
    }

    #[test]
    fn large_usecase_class_and_boundary_indexes_preserve_first_match_and_parent_order() {
        const COUNT: usize = 10_000;
        let mut model = shared_style_model(vec!["fill:teal".into()]);
        let template = model.nodes.pop().unwrap();
        model.nodes.clear();
        for index in 0..COUNT {
            let class = format!("class-{index}");
            let boundary = format!("boundary-{index}");
            model.class_defs.push(UsecaseClassDef {
                id: class.clone(),
                styles: vec![format!("stroke-width:{index}px")],
            });
            let mut node = template.clone();
            node.id = format!("node-{index}");
            node.parent_id = Some(boundary.clone());
            node.classes.push(class);
            model.boundaries.push(UsecaseBoundary {
                id: boundary,
                label: "Boundary".into(),
                label_type: UsecaseLabelType::Text,
                members: vec![node.id.clone()],
                package: false,
                classes: Vec::new(),
                styles: Vec::new(),
            });
            model.nodes.push(node);
        }
        for id in ["default", "class-9999"] {
            model.class_defs.push(UsecaseClassDef {
                id: id.into(),
                styles: vec!["fill:red".into()],
            });
        }

        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        let nodes = measure_source_styles(&model, &meter, false).unwrap();
        assert_eq!(nodes.len(), 2 * COUNT);
        for (index, node) in nodes[..COUNT].iter().enumerate() {
            let boundary = &nodes[COUNT + index];
            assert_eq!(node.id, format!("node-{index}"));
            assert_eq!(node.parent.as_deref(), Some(boundary.id.as_str()));
            assert_eq!(boundary.id, format!("boundary-{index}"));
            assert_eq!(boundary.source_style, "fill:teal !important;");
            assert_eq!(
                node.source_style,
                format!("fill:teal !important;stroke-width:{index}px !important;")
            );
        }
    }

    #[test]
    fn classic_usecase_default_class_observes_work_and_retained_limits() {
        use merman_render_core::resources::{ResourceLimitId, ResourceLimitPhase};

        for (limit, max, declarations) in [
            (
                ResourceLimitId::MaxLayoutWorkUnits,
                128,
                vec!["fill:teal".into(); 128],
            ),
            (
                ResourceLimitId::MaxPreparedTextRetainedBytes,
                128,
                vec![format!("fill:{}", "x".repeat(256))],
            ),
            (
                ResourceLimitId::MaxPreparedTextRetainedBytes,
                128,
                vec![format!("font-family:{}", "x".repeat(150))],
            ),
        ] {
            let policy = RenderResourcePolicy::constrained()
                .with_limit(limit, max)
                .unwrap();
            let meter = Arc::new(OperationWorkMeter::new(policy));
            assert!(measure_source_styles(&shared_style_model(Vec::new()), &meter, false).is_ok());
            let meter = Arc::new(OperationWorkMeter::new(policy));
            assert!(matches!(
                measure_source_styles(&shared_style_model(declarations), &meter, false),
                Err(Error::ResourceLimitExceeded(error))
                    if error.limit == limit.as_str() && error.phase == ResourceLimitPhase::LayoutModel
                        && error.max == max && error.actual > max
            ));
            assert_eq!(meter.prepared_text_retained_bytes(), 0);
        }
    }

    #[test]
    fn classic_usecase_label_styles_hold_their_retained_reservation() {
        use merman_render_core::resources::ResourceLimitId;

        let family = "x".repeat(150);
        let model = shared_style_model(vec![format!("font-family:{family}")]);
        let meter = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::constrained()));
        let mut nodes = measure_source_styles(&model, &meter, false).unwrap();
        let retained = meter.prepared_text_retained_bytes();
        let label = nodes.pop().unwrap().label;
        assert_eq!(label.styles["font-family"], family);
        assert_eq!(label.style.font_family.as_deref(), Some(family.as_str()));
        assert_eq!(meter.prepared_text_retained_bytes(), retained);
        drop(nodes);
        assert_eq!(meter.prepared_text_retained_bytes(), retained / 2);
        assert!(retained / 2 > 2 * family.len() + size_of::<(String, String)>());
        drop(label);
        assert_eq!(meter.prepared_text_retained_bytes(), 0);

        let policy = RenderResourcePolicy::constrained()
            .with_limit(ResourceLimitId::MaxPreparedTextRetainedBytes, retained - 1)
            .unwrap();
        let meter = Arc::new(OperationWorkMeter::new(policy));
        assert!(matches!(
            measure_source_styles(&model, &meter, false),
            Err(Error::ResourceLimitExceeded(error))
                if error.limit == ResourceLimitId::MaxPreparedTextRetainedBytes.as_str()
        ));
        assert_eq!(meter.prepared_text_retained_bytes(), 0);
    }

    #[test]
    fn native_source_styles_coalesce_shared_resets_and_keep_opaque_css_order() {
        let declarations = (0..64)
            .flat_map(|_| ["fill:#111111", "stroke-width:2px", "all:initial"])
            .chain([
                "fill:var(--panel)",
                "--panel:#102030",
                "mask-image:var(--before) !important",
                "all:initial !important",
                "mask-image:var(--after) !important",
                "sTrOkE-wIdTh:8px !important",
                "stroke-width:bogus !important",
                "--panel:#405060 !important",
            ])
            .map(str::to_owned)
            .collect();
        let model = shared_style_model(declarations);
        let meter = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::default()));
        for node in measure_native_styles(&model, &meter).unwrap() {
            let style = node.source_style.as_str();
            assert_eq!(style.matches(';').count(), 25, "{style}");
            assert!(style.starts_with("fill:var(--panel) !important;--panel:#102030 !important;"));
            assert!(style.contains("mask-image:var(--before) !important;fill:black !important;"));
            assert!(style.contains("mask:none !important;clip-path:none !important;"));
            assert!(style.ends_with(concat!(
                "mask-image:var(--after) !important;sTrOkE-wIdTh:8px !important;",
                "stroke-width:bogus !important;--panel:#405060 !important;"
            )));
        }
    }

    #[test]
    fn native_source_styles_charge_shared_declaration_work() {
        use merman_model::{CancelReason, OperationControl, OperationPhase};
        use merman_render_core::resources::{ResourceLimitId, ResourceLimitPhase};

        let model = shared_style_model(vec!["all:initial".to_owned(); 64]);
        let policy = RenderResourcePolicy::constrained()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 8)
            .unwrap();
        let control = OperationControl::new();
        let meter = Arc::new(OperationWorkMeter::new_with_control(
            policy,
            control.clone(),
        ));
        assert!(matches!(
            measure_native_styles(&model, &meter),
            Err(Error::ResourceLimitExceeded(limit))
                if limit.limit == ResourceLimitId::MaxLayoutWorkUnits.as_str()
                    && limit.phase == ResourceLimitPhase::LayoutModel
                    && limit.actual > limit.max
                    && limit.max == 8
        ));
        assert_eq!(meter.prepared_text_retained_bytes(), 0);

        let control = OperationControl::new();
        let meter = Arc::new(OperationWorkMeter::new_with_control(
            policy,
            control.clone(),
        ));
        control.cancel();
        assert!(matches!(
            measure_native_styles(&model, &meter),
            Err(Error::Cancelled(cancelled))
                if cancelled.phase == OperationPhase::Layout && cancelled.reason == CancelReason::Requested
        ));
        assert_eq!(meter.used(), 0);
    }

    #[test]
    fn native_source_styles_admit_retained_bytes_across_elements() {
        use merman_render_core::resources::{
            RenderResourceProfile, ResourceLimitId, ResourceLimitOverride, ResourceLimitPhase,
        };

        let model = shared_style_model(vec!["stroke-width:8px".to_owned()]);
        let policy = RenderResourcePolicy::constrained();
        let meter = Arc::new(OperationWorkMeter::new(policy));
        let mut nodes = measure_native_styles(&model, &meter).unwrap();
        assert_eq!(nodes.len(), 2);
        assert!(
            nodes
                .iter()
                .all(|node| node.source_style.as_str() == "stroke-width:8px !important;")
        );
        let bytes = meter.prepared_text_retained_bytes();
        assert!(bytes >= 2 * "stroke-width:8px !important;".len());

        let last = nodes.pop().unwrap();
        assert_eq!(meter.prepared_text_retained_bytes(), bytes);
        drop(nodes);
        assert_eq!(meter.prepared_text_retained_bytes(), bytes / 2);
        drop(last);
        assert_eq!(meter.prepared_text_retained_bytes(), 0);

        let id = ResourceLimitId::MaxPreparedTextRetainedBytes;
        let exact = Arc::new(OperationWorkMeter::new(
            policy.with_limit(id, bytes).unwrap(),
        ));
        let nodes = measure_native_styles(&model, &exact).unwrap();
        assert_eq!(exact.prepared_text_retained_bytes(), bytes);
        drop(nodes);

        let below = Arc::new(OperationWorkMeter::new(
            policy.with_limit(id, bytes - 1).unwrap(),
        ));
        let Err(Error::ResourceLimitExceeded(error)) = measure_native_styles(&model, &below) else {
            panic!("the second style should exceed the cumulative retained-byte limit");
        };
        assert_eq!(error.phase, ResourceLimitPhase::LayoutModel);
        assert_eq!(error.limit, id.as_str());
        assert_eq!(error.profile, RenderResourceProfile::Constrained);
        assert_eq!(error.actual, bytes);
        assert_eq!(error.max, bytes - 1);
        assert_eq!(
            error.explicit_overrides,
            [ResourceLimitOverride {
                id,
                value: bytes - 1
            }]
        );
        assert_eq!(below.prepared_text_retained_bytes(), 0);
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
    fn native_self_loop_style_copies_observe_retained_budget() {
        use merman_render_core::resources::ResourceLimitId;

        let mut model = styled_model();
        model.class_defs.clear();
        for node in &mut model.nodes {
            node.styles.clear();
        }
        model.relationships[0].target = "A".into();
        let config = json!({"htmlLabels": false});
        let mut css = UsecaseCssBinding::new(&config);
        css.source_css_cascade = true;
        let config = crate::test_support::presentation_config(config);
        let measure_loop = |policy| {
            let meter = Arc::new(OperationWorkMeter::new(policy));
            let mut work = OperationLayoutWorkControl::new(Arc::clone(&meter));
            let (nodes, edges) = measure(
                &model,
                &config,
                &css,
                &DeterministicTextMeasurer::default(),
                None,
                &mut work,
                #[cfg(feature = "layout-grid")]
                None,
            )
            .unwrap();
            (nodes, edges, work, meter)
        };

        let policy = RenderResourcePolicy::constrained();
        let (mut nodes, mut edges, mut work, meter) = measure_loop(policy);
        let single = meter.prepared_text_retained_bytes();
        super::super::dagre::expand_self_loops(
            &mut nodes,
            &mut edges,
            &css.generic_font,
            &mut work,
        )
        .unwrap();
        assert_eq!(edges.len(), 3);
        assert_eq!(meter.prepared_text_retained_bytes(), 3 * single);
        drop(edges);
        assert_eq!(meter.prepared_text_retained_bytes(), 0);

        let id = ResourceLimitId::MaxPreparedTextRetainedBytes;
        let (mut nodes, mut edges, mut work, meter) =
            measure_loop(policy.with_limit(id, 3 * single - 1).unwrap());
        assert!(matches!(
            super::super::dagre::expand_self_loops(&mut nodes, &mut edges, &css.generic_font, &mut work),
            Err(Error::ResourceLimitExceeded(limit)) if limit.limit == id.as_str()
        ));
        assert_eq!(meter.prepared_text_retained_bytes(), 0);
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
