use super::*;
use crate::math::{NativeMathFallbackPolicy, PreparedMathVectorProjection};
use crate::paint_scene::{
    SceneBox, SceneColor, SceneItem, ScenePathCommand, SceneText, SceneTextAnchor,
    SceneTextBaseline, SceneTextStyle,
};
use crate::text::{
    FontStyle, resolve_css_font_weight, svg_text_vertical_extents_px,
    svg_title_bbox_vertical_extents_px,
};

#[derive(Debug)]
pub(super) struct Label {
    rows: Vec<Row>,
    policy: NativeMathFallbackPolicy,
    px_per_em: f64,
}

#[derive(Debug, Default)]
pub(super) struct Row {
    pub(super) width: f64,
    pub(super) ascent: f64,
    pub(super) descent: f64,
    parts: Vec<(f64, Part)>,
    payload_bytes: usize,
}

#[derive(Debug)]
pub(super) enum Part {
    Formula {
        vector: Box<PreparedMathVectorProjection>,
        ascent: f64,
    },
    Prose(Prose),
    UnavailableFormula(Option<Prose>),
}

impl Part {
    fn bytes(&self) -> usize {
        match self {
            Self::Formula { vector, .. } => vector.retained_bytes(),
            Self::Prose(prose) | Self::UnavailableFormula(Some(prose)) => prose.bytes(),
            Self::UnavailableFormula(None) => 0,
        }
    }
}

#[derive(Debug)]
pub(super) struct Prose {
    text: String,
    font_family: Option<String>,
    size: f64,
    weight: u16,
    style: FontStyle,
    fill: Option<SceneColor>,
}

impl Prose {
    pub(super) fn new(text: String, style: &TextStyle, fill: Option<&str>) -> Self {
        Self {
            text,
            font_family: style.font_family.clone(),
            size: effective_font_size(style.font_size),
            weight: style
                .font_weight
                .as_deref()
                .and_then(|weight| resolve_css_font_weight(weight, 400))
                .unwrap_or(400),
            style: match style.font_style.as_deref() {
                Some("italic") => FontStyle::Italic,
                Some("oblique") => FontStyle::Oblique,
                _ => FontStyle::Normal,
            },
            fill: fill.and_then(merman_model::css_color::parse).map(|color| {
                let channels = color.rgba;
                SceneColor {
                    red: channels.red,
                    green: channels.green,
                    blue: channels.blue,
                    alpha: channels.alpha,
                }
            }),
        }
    }

    pub(super) fn bytes(&self) -> usize {
        self.text
            .capacity()
            .saturating_add(self.font_family.as_ref().map_or(0, String::capacity))
    }

    fn scene<'a>(
        &'a self,
        position: [f64; 2],
        style: SceneTextStyle<'a>,
        bounds: SceneBox,
        meter: &OperationWorkMeter,
    ) -> crate::Result<SceneItem<'a>> {
        meter.charge_emit_work(1 + self.text.len().div_ceil(32))?;
        let text = SceneText {
            text: &self.text,
            position,
            dy: 0.0,
            anchor: SceneTextAnchor::Start,
            baseline: SceneTextBaseline::Alphabetic,
            reserved_bounds: Some(bounds),
            style: SceneTextStyle {
                size: self.size,
                weight: Some(self.weight),
                style: self.style,
                fill: self.fill.unwrap_or(style.fill),
                ..style
            },
        };
        Ok(self
            .font_family
            .as_deref()
            .map_or(SceneItem::Text(text), |font_family| {
                SceneItem::TextWithFontStack { text, font_family }
            }))
    }
}

impl Row {
    fn height(&self) -> f64 {
        self.ascent + self.descent
    }

    fn append(&mut self, other: Self) {
        self.parts.extend(
            other
                .parts
                .into_iter()
                .map(|(x, part)| (self.width + x, part)),
        );
        self.payload_bytes = self.payload_bytes.saturating_add(other.payload_bytes);
        self.width += other.width;
        self.ascent = self.ascent.max(other.ascent);
        self.descent = self.descent.max(other.descent);
    }

    fn inline(width: f64, ascent: f64, descent: f64, part: Part) -> Self {
        Self::with_parts(width, ascent, descent, vec![(0.0, part)])
    }

    pub(super) fn with_parts(
        width: f64,
        ascent: f64,
        descent: f64,
        parts: Vec<(f64, Part)>,
    ) -> Self {
        let payload_bytes = parts.iter().fold(0usize, |bytes, (_, part)| {
            bytes.saturating_add(part.bytes())
        });
        Self {
            width,
            ascent,
            descent,
            parts,
            payload_bytes,
        }
    }

    fn bytes(&self) -> usize {
        self.payload_bytes.saturating_add(
            self.parts
                .capacity()
                .saturating_mul(size_of::<(f64, Part)>()),
        )
    }
}

impl Label {
    pub(super) fn bytes(&self) -> usize {
        self.rows.iter().fold(
            size_of::<Self>().saturating_add(self.rows.capacity().saturating_mul(size_of::<Row>())),
            |bytes, row| bytes.saturating_add(row.bytes()),
        )
    }

    pub(super) fn scene<'a>(
        &'a self,
        origin: [f64; 2],
        (style, bounds): (SceneTextStyle<'a>, SceneBox),
        policy: NativeMathFallbackPolicy,
        commands: &mut Vec<ScenePathCommand>,
        meter: &OperationWorkMeter,
    ) -> crate::Result<Vec<CompactMathSceneItem<'a>>> {
        if self.policy != policy {
            return Err(crate::Error::InvalidModel {
                message: "compact math requires the policy used during layout".to_owned(),
            });
        }
        let mut top = origin[1];
        let mut items = Vec::new();
        let width = self.rows.iter().map(|row| row.width).fold(0.0, f64::max);
        for row in &self.rows {
            meter.checkpoint(OperationPhase::Emit)?;
            let left = origin[0] + (width - row.width) / 2.0;
            let baseline = top + row.ascent;
            for (x, part) in &row.parts {
                meter.charge_emit_work(1)?;
                let x = left + x;
                match part {
                    Part::Formula { vector, ascent } => vector.append_scene(
                        [x, baseline - ascent],
                        self.px_per_em,
                        style.fill,
                        commands,
                        &mut items,
                        meter,
                    )?,
                    Part::Prose(prose) | Part::UnavailableFormula(Some(prose)) => {
                        if matches!(part, Part::UnavailableFormula(_))
                            && policy == NativeMathFallbackPolicy::Strict
                        {
                            policy.unavailable_source(&prose.text, meter)?;
                        }
                        items.push((prose.scene([x, baseline], style, bounds, meter)?, 0..0));
                    }
                    Part::UnavailableFormula(None) => {}
                }
            }
            top += row.height();
        }
        Ok(items)
    }
}

pub(super) fn prepare(
    classification: MathLabelClassification,
    request: PrepareMathLabelRequest<'_>,
    color: ratex_types::Color,
    policy: NativeMathFallbackPolicy,
    meter: &OperationWorkMeter,
) -> Result<MathPreparationOutcome, OperationWorkError> {
    let lines = match classification {
        MathLabelClassification::Pure(lines) => lines
            .into_iter()
            .map(|formulas| ClassifiedMathLine {
                segments: formulas
                    .into_iter()
                    .map(ClassifiedMathSegment::Formula)
                    .collect(),
            })
            .collect(),
        MathLabelClassification::Mixed(lines) => lines,
        MathLabelClassification::NotMath => unreachable!("handled before compact preparation"),
    };
    let px_per_em = effective_font_size(request.style.font_size);
    let mut label = Label {
        rows: Vec::new(),
        policy,
        px_per_em,
    };
    let mut retained = size_of::<Label>();
    let mut max_math_height: f64 = 0.0;
    let unavailable =
        MathPreparationOutcome::Unavailable(MathPreparationUnavailable::BackendDeclined);
    let max_width = request
        .max_width_px
        .filter(|width| width.is_finite() && *width > 0.0);
    for line in lines {
        let mut row = Row::default();
        for segment in line.segments {
            meter.charge(1)?;
            let prefix = retained.saturating_add(row.bytes());
            let pieces = match segment {
                ClassifiedMathSegment::Formula(source) => {
                    let formula =
                        prepare_compiled_ratex_formula(&source, color, request, meter, prefix)?;
                    let maybe_vector = formula.and_then(|formula| {
                        let vector = formula.vector?;
                        let height = vector.height_em * px_per_em;
                        Some((
                            vector,
                            height,
                            (formula.baseline_em * px_per_em).clamp(0.0, height),
                        ))
                    });
                    let inline = if let Some((vector, height, ascent)) = maybe_vector {
                        max_math_height = max_math_height.max(height);
                        Row::inline(
                            vector.width_em * px_per_em,
                            ascent,
                            height - ascent,
                            Part::Formula {
                                vector: Box::new(vector),
                                ascent,
                            },
                        )
                    } else if policy == NativeMathFallbackPolicy::Drop {
                        Row::inline(0.0, 0.0, 0.0, Part::UnavailableFormula(None))
                    } else if let Some(measurer) = request.text_measurer {
                        plain_prose(format!("$${source}$$"), request.style, measurer, |prose| {
                            Part::UnavailableFormula(Some(prose))
                        })
                    } else {
                        return Ok(unavailable);
                    };
                    vec![inline]
                }
                ClassifiedMathSegment::Text(text) => {
                    let Some(measurer) = request.text_measurer else {
                        return Ok(unavailable);
                    };
                    let Some(prose) =
                        prose_rows(text, request, measurer, max_width, prefix, meter)?
                    else {
                        return Ok(unavailable);
                    };
                    prose
                }
            };
            for (index, piece) in pieces.into_iter().enumerate() {
                if index > 0
                    || (!row.parts.is_empty()
                        && max_width.is_some_and(|max| row.width + piece.width > max))
                {
                    push_row(&mut label, std::mem::take(&mut row), &mut retained);
                }
                row.append(piece);
                preflight_raw_math_output(request, meter, retained.saturating_add(row.bytes()))?;
            }
        }
        if row.height() == 0.0 {
            row.ascent = blank_math_row_height_px(request.shell, px_per_em);
        }
        push_row(&mut label, row, &mut retained);
        preflight_raw_math_output(request, meter, retained)?;
    }
    let metrics = TextMetrics {
        width: label.rows.iter().map(|row| row.width).fold(0.0, f64::max),
        height: label.rows.iter().map(Row::height).sum(),
        line_count: label.rows.len(),
    };
    if !valid_metrics(&metrics) {
        return Ok(unavailable);
    }
    let artifact = PreparedMathLabel {
        metrics,
        max_line_height_px: label.rows.iter().map(Row::height).fold(0.0, f64::max),
        max_math_height_px: (max_math_height > 0.0).then_some(max_math_height),
        browser_xhtml: Arc::from(""),
        occurrence_id: None,
        native_projection: None,
        fallback_source: None,
        owns_fallback_source: false,
        compact: Some(Box::new(label)),
    };
    meter.preflight_prepared_text_retained_bytes(
        request
            .owner_retained_bytes
            .saturating_add(artifact.retained_bytes()),
    )?;
    Ok(MathPreparationOutcome::Prepared(Arc::new(artifact)))
}

fn push_row(label: &mut Label, row: Row, retained: &mut usize) {
    let old_capacity = label.rows.capacity();
    *retained = retained.saturating_add(row.bytes());
    label.rows.push(row);
    *retained = retained
        .saturating_add((label.rows.capacity() - old_capacity).saturating_mul(size_of::<Row>()));
}

fn plain_prose(
    text: String,
    style: &TextStyle,
    measurer: &dyn TextMeasurer,
    part: impl FnOnce(Prose) -> Part,
) -> Row {
    let style = TextStyle {
        font_size: effective_font_size(style.font_size),
        ..style.clone()
    };
    let width = measurer.measure(&text, &style).width;
    let (above, below) = svg_text_vertical_extents_px(
        measurer,
        &text,
        &style,
        svg_title_bbox_vertical_extents_px(&style),
    );
    Row::inline(width, above, below, part(Prose::new(text, &style, None)))
}

fn prose_rows(
    text: String,
    request: PrepareMathLabelRequest<'_>,
    measurer: &dyn TextMeasurer,
    max_width: Option<f64>,
    prefix: usize,
    meter: &OperationWorkMeter,
) -> Result<Option<Vec<Row>>, OperationWorkError> {
    #[cfg(feature = "styled-html-labels")]
    if request.shell == MathLabelShell::Flowchart
        && (super::super::contains_html_prose(&text)
            || max_width.is_some_and(|width| measurer.measure(&text, request.style).width > width))
    {
        let mut lines = Some(Vec::new());
        let mut retained = prefix;
        measure_compiled_mixed_prose(
            request,
            measurer,
            &text,
            max_width,
            meter,
            &mut lines,
            &mut retained,
        )?;
        return Ok(lines.map(|lines| {
            lines
                .into_iter()
                .map(mixed_projection::Line::into_compact)
                .collect()
        }));
    }
    let _ = (max_width, prefix, meter);
    let text = crate::entities::decode_svg_text_content_entities(&text).into_owned();
    Ok(Some(vec![plain_prose(
        text,
        request.style,
        measurer,
        Part::Prose,
    )]))
}
