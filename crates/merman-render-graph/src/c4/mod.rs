use geometry::{C4TextRowLayout, C4UnifiedTextRows};
use merman_model::OperationPhase;
use merman_model::families::c4::{C4DiagramModel, C4RelationOffset, C4Shape, parse_integer_prefix};
use merman_render_core::Result;
use merman_render_core::entities::decode_svg_text_content_entities;
use merman_render_core::resources::OperationWorkMeter;
use merman_render_core::text::{
    TextMeasurer, TextMetrics, TextStyle,
    line_break::split_mermaid_common_br_lines,
    measure_mermaid_text_dimensions_with_checkpoint,
    measurement::{TextMeasurementOperation, measurement_reuse_key},
    wrap_label_like_mermaid_lines_with_checkpoint,
};
use serde_json::Value;
use std::borrow::Cow;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

mod boundary_tree;
#[cfg(feature = "native-compact")]
mod compact;
mod config;
mod geometry;
mod native_theme;
mod theme;

pub use boundary_tree::C4BoundaryTree;
#[cfg(feature = "native-compact")]
pub use compact::with_c4_compact_scene;
use config::{C4_DEFAULT_FONT_FAMILY, C4_ELEMENT_TYPES};
pub use config::{C4ConfigView, C4LayoutSettings, C4Look};
pub use geometry::{
    C4BoundaryLayout, C4DiagramLayout, C4ImageLayout, C4RelLayout, C4ShapeLayout, C4TextBlockLayout,
};
pub use native_theme::C4NativeStyle;
pub use theme::C4ClusterThemePlan;

type C4Model = C4DiagramModel;
type C4Conf = C4LayoutSettings;

// Mermaid's unified `fr-rect` handler reserves an eight-pixel frame on each side. Neo changes
// only the label padding; it does not use the separate `shadedProcess` geometry.
pub const C4_FRAMED_FRAME_WIDTH: f64 = 8.0;
pub(crate) const C4_NEO_FRAMED_LABEL_PADDING_X: f64 = 28.0;
pub(crate) const C4_NEO_FRAMED_LABEL_PADDING_Y: f64 = 12.0;
pub const C4_ROUNDED_RADIUS: f64 = 12.0;
pub(crate) const C4_TECHNOLOGY_GAP: f64 = 5.0;

pub fn c4_cap_radius(diameter: f64) -> f64 {
    (diameter / 2.0) / (2.5 + diameter / 50.0)
}

pub(crate) fn c4_person_head_radius(width: f64) -> f64 {
    (width * 0.23).clamp(16.0, 56.0)
}

pub struct C4PersonOutline {
    pub head_radius: f64,
    pub head_y: f64,
    pub body_height: f64,
    pub body_radius: f64,
    pub body_top: f64,
}

impl C4PersonOutline {
    const BODY_RADIUS_PER_WIDTH: f64 = 0.177;

    pub fn new(width: f64, height: f64) -> Self {
        let head_radius = c4_person_head_radius(width);
        let overlap = head_radius * 0.27;
        let body_height = (height - (2.0 * head_radius - overlap)).max(1.0);
        let body_radius = (width * Self::BODY_RADIUS_PER_WIDTH).min(body_height * 0.45);
        let total_height = body_height + 2.0 * head_radius - overlap;
        let top = -total_height / 2.0;
        Self {
            head_radius,
            head_y: top + head_radius,
            body_height,
            body_radius,
            body_top: top + 2.0 * head_radius - overlap,
        }
    }

    /// Grows the painted body while keeping its straight silhouette runs usable for ports.
    #[cfg(feature = "layout-shoal")]
    #[doc(hidden)]
    pub fn size_for_body_ports(width: f64, height: f64, across: f64, down: f64) -> [f64; 2] {
        let body_height = Self::new(width, height).body_height;
        let width = width.max((across / (1.0 - 2.0 * Self::BODY_RADIUS_PER_WIDTH)).next_up());
        let resized = Self::new(width, height);
        let head_height = resized.body_top - (resized.head_y - resized.head_radius);
        let required_body = down + 2.0 * width * Self::BODY_RADIUS_PER_WIDTH;
        [
            width,
            height.max((head_height + body_height.max(required_body)).next_up()),
        ]
    }
}

pub(crate) fn c4_relation_offset(offset: Option<&C4RelationOffset>) -> f64 {
    // Mermaid applies parseInt to the JavaScript string form of the value. A numeric 1e21
    // therefore becomes 1, while an authored decimal string keeps its full integer prefix.
    match offset {
        None => 0.0,
        Some(C4RelationOffset::Number(value)) if *value == 0.0 || value.is_nan() => 0.0,
        Some(C4RelationOffset::Number(value)) => {
            parse_integer_prefix(ryu_js::Buffer::new().format(*value)).unwrap_or(f64::NAN)
        }
        Some(C4RelationOffset::String(value)) if value.is_empty() => 0.0,
        Some(C4RelationOffset::String(value)) => parse_integer_prefix(value).unwrap_or(f64::NAN),
    }
}

pub fn c4_relation_markers(kind: &str) -> (bool, bool) {
    (matches!(kind, "birel" | "rel_b"), kind != "rel_b")
}

pub(crate) fn c4_text_row_offset(row: usize, line_count: usize, font_size: f64) -> f64 {
    row as f64 * font_size - (font_size * (line_count as f64 - 1.0)) / 2.0
}

/// The unified Mermaid shape used to draw a C4 element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum C4NodeShape {
    Rounded,
    Framed,
    Person,
    Cylinder,
    HorizontalCylinder,
}

fn value_string(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn keyword_shape(value: Option<&str>) -> Option<C4NodeShape> {
    match value?.to_ascii_lowercase().as_str() {
        "person" => Some(C4NodeShape::Person),
        "box" | "rounded" => Some(C4NodeShape::Rounded),
        "component" => Some(C4NodeShape::Framed),
        "cylinder" | "database" | "db" => Some(C4NodeShape::Cylinder),
        "queue" | "pipe" => Some(C4NodeShape::HorizontalCylinder),
        _ => None,
    }
}

#[cfg(feature = "native-compact")]
fn c4_sprite_is_shape(sprite: &Value) -> bool {
    keyword_shape(value_string(Some(sprite))).is_some()
}

/// Resolves `$shape`, `$sprite`, `$tags`, and the legacy C4 element type in the
/// same order as Mermaid's `c4ShapeAdapter`.
pub fn c4_node_shape(shape: &C4Shape) -> C4NodeShape {
    keyword_shape(value_string(shape.shape.as_ref()))
        .or_else(|| keyword_shape(value_string(shape.sprite.as_ref())))
        .or_else(|| {
            value_string(shape.tags.as_ref()).and_then(|tags| {
                tags.split(',')
                    .find_map(|tag| keyword_shape(Some(tag.trim())))
            })
        })
        .unwrap_or_else(|| match shape.type_c4_shape.as_str() {
            "person" | "external_person" => C4NodeShape::Person,
            value if value.ends_with("_db") => C4NodeShape::Cylinder,
            value if value.ends_with("_queue") => C4NodeShape::HorizontalCylinder,
            _ => C4NodeShape::Rounded,
        })
}

fn c4_node_shape_input_bytes(shape: &C4Shape) -> usize {
    [&shape.shape, &shape.sprite, &shape.tags]
        .into_iter()
        .filter_map(|value| value.as_ref().and_then(Value::as_str))
        .fold(shape.type_c4_shape.as_str().len(), |bytes, value| {
            bytes.saturating_add(value.len())
        })
}

fn c4_stereotype_name(type_c4_shape: &str) -> String {
    let base = type_c4_shape
        .strip_prefix("external_")
        .unwrap_or(type_c4_shape);
    let base = base
        .strip_suffix("_db")
        .or_else(|| base.strip_suffix("_queue"))
        .unwrap_or(base);
    match base {
        "person" => "Person".to_string(),
        "system" => "Software System".to_string(),
        "container" => "Container".to_string(),
        "component" => "Component".to_string(),
        other => other.replace('_', " "),
    }
}

/// Returns the structured stereotype line used by the unified C4 label helper.
pub(crate) fn c4_stereotype_text(shape: &C4Shape) -> String {
    let stereotype = c4_stereotype_name(shape.type_c4_shape.as_str());
    match shape
        .techn
        .as_ref()
        .map(|text| text.as_str())
        .filter(|s| !s.is_empty())
    {
        Some(technology) => format!("[{stereotype}: {technology}]"),
        None => format!("[{stereotype}]"),
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct TextMeasure {
    width: f64,
    height: f64,
    line_count: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct UnifiedTextMeasure {
    pub(crate) metrics: TextMeasure,
    pub(crate) render_plan: C4UnifiedTextRows,
}

struct C4LegacyWrapMeasurer<'a> {
    measurer: &'a dyn TextMeasurer,
    work: &'a OperationWorkMeter,
}

impl TextMeasurer for C4LegacyWrapMeasurer<'_> {
    fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
        let dimensions = (|| -> merman_render_core::Result<_> {
            self.work.charge(text.len().saturating_add(1))?;
            measure_mermaid_text_dimensions_with_checkpoint(self.measurer, text, style, || {
                self.work.charge(1)?;
                Ok(())
            })
        })();
        // The wrapping helper checks the same sticky operation terminal immediately after
        // every infallible width probe, before it can consume a failed probe's result.
        dimensions.map_or_else(
            |_| TextMetrics {
                width: 0.0,
                height: 0.0,
                line_count: 0,
            },
            |dimensions| TextMetrics {
                width: dimensions.width.max(0) as f64,
                height: dimensions.height.max(0) as f64,
                line_count: 1,
            },
        )
    }

    fn measure_svg_simple_text_bbox_width_for_wrap_px(&self, text: &str, style: &TextStyle) -> f64 {
        self.measure(text, style).width
    }
}

/// Prepares the legacy boundary/relationship text consumed by Mermaid's `byTspan` path.
///
/// As in `calcC4ShapeTextWH`, `text` retains `wrapLabel`'s actual output. Only inserted
/// common break tags delimit its rows; literal newlines and entity spellings remain text.
fn prepare_c4_legacy_text(
    measurer: &dyn TextMeasurer,
    text: &str,
    style: &TextStyle,
    wrap: bool,
    text_limit_width: Option<f64>,
    work: &OperationWorkMeter,
) -> merman_render_core::Result<C4TextBlockLayout> {
    work.charge(text.len().saturating_add(1))?;
    let source_rows = split_mermaid_common_br_lines(text);
    if wrap {
        let text_limit_width = match text_limit_width {
            Some(width) => width,
            None => measure_mermaid_text_dimensions_with_checkpoint(measurer, text, style, || {
                work.charge(1)?;
                Ok(())
            })?
            .width
            .max(0) as f64,
        };
        let text = if source_rows.len() > 1 {
            // Mermaid's hasBreaks short-circuit preserves authored tag spellings and empty rows.
            text.to_owned()
        } else if text.bytes().all(|byte| byte == b' ') {
            // wrapLabel drops empty ASCII-space-delimited words, including all-space labels.
            String::new()
        } else {
            let lines = wrap_label_like_mermaid_lines_with_checkpoint(
                text,
                &C4LegacyWrapMeasurer { measurer, work },
                style,
                text_limit_width,
                || {
                    work.charge(1)?;
                    Ok(())
                },
            )?;
            for line in &lines {
                work.charge(line.len().saturating_add(1))?;
            }
            lines.join("<br/>")
        };
        work.charge(text.len().saturating_add(1))?;
        let dimensions =
            measure_mermaid_text_dimensions_with_checkpoint(measurer, &text, style, || {
                work.charge(1)?;
                Ok(())
            })?;
        return Ok(C4TextBlockLayout {
            line_count: split_mermaid_common_br_lines(&text).len(),
            text,
            y: 0.0,
            width: text_limit_width,
            height: dimensions.height.max(0) as f64,
            render_plan: None,
        });
    }

    // The unwrapped upstream branch probes each row independently; an empty row contributes
    // zero height here, unlike the wrapped calculateTextHeight call on the complete label.
    let mut width = 0.0_f64;
    let mut height = 0.0_f64;
    for line in &source_rows {
        work.charge(line.len().saturating_add(1))?;
        let dimensions =
            measure_mermaid_text_dimensions_with_checkpoint(measurer, line, style, || {
                work.charge(1)?;
                Ok(())
            })?;
        width = width.max(dimensions.width.max(0) as f64);
        height += dimensions.height.max(0) as f64;
    }
    Ok(C4TextBlockLayout {
        text: text.to_owned(),
        y: 0.0,
        width,
        height,
        line_count: source_rows.len(),
        render_plan: None,
    })
}

/// Measures one section of the unified C4 label.
///
/// Unlike the legacy C4 path, the unified label helper sizes from the rendered
/// section's actual wrapped bounding box; the configured wrap width is only a
/// line-breaking constraint. Boundaries and relationships use the separate
/// legacy preparation above and retain Mermaid's fixed-width path.
/// The caller prepays the ordinary text pass. Additional wrapping probes are metered here.
fn measure_c4_unified_text_with_work(
    measurer: &dyn TextMeasurer,
    text: &str,
    style: &TextStyle,
    wrap: bool,
    text_limit_width: f64,
    work: &OperationWorkMeter,
) -> Result<UnifiedTextMeasure> {
    work.checkpoint(OperationPhase::Layout)?;
    let source_lines = c4_source_word_lines(text);
    // Mermaid's `createText` installs `font-weight="normal"` and
    // `font-style="normal"` on the temporary tspans used by its line-fitting
    // probe. `c4LabelHelper` removes those attributes only after wrapping, so
    // the final section can inherit C4 typography such as the bold name style.
    // Keep those two measurement phases distinct: wrapping follows the
    // temporary normal text, while the final bounds use the rendered style.
    let mut wrapping_style = style.clone();
    wrapping_style.font_weight = Some("normal".to_string());
    wrapping_style.font_style = Some("normal".to_string());
    let probe = C4WrapProbe {
        measurer,
        style: &wrapping_style,
        work,
        max_width: text_limit_width,
        builtin_width: measurement_reuse_key(measurer, TextMeasurementOperation::ComputedLength)
            .is_some(),
    };
    let mut rows = c4_wrap_source_word_lines(source_lines, wrap, &probe)?;
    let mut left: f64 = 0.0;
    let mut right: f64 = 0.0;
    let mut top = f64::INFINITY;
    let mut bottom = f64::NEG_INFINITY;
    for (index, row) in rows.iter_mut().enumerate() {
        work.checkpoint(OperationPhase::Layout)?;
        let row_text = c4_visible_row(&row.words);
        if row_text.is_empty() {
            continue;
        }
        let (row_left, row_right) = measurer.measure_svg_text_bbox_x(&row_text, style);
        let row_left = row_left.max(0.0);
        let row_right = row_right.max(0.0);
        row.reserved_x = Some((row_left, row_right));
        left = left.max(row_left);
        right = right.max(row_right);
        work.checkpoint(OperationPhase::Layout)?;
        let y = measurer.measure_svg_create_text_bbox_y_offset_px(&row_text, style)
            + index as f64 * style.font_size.max(0.0) * 1.1;
        work.checkpoint(OperationPhase::Layout)?;
        let height = measurer
            .measure_svg_raw_text_bbox_height_px(&row_text, style)
            .max(0.0);
        if height > 0.0 {
            top = top.min(y);
            bottom = bottom.max(y + height);
        }
    }
    work.checkpoint(OperationPhase::Layout)?;
    // Rows are already final DOM text. Their decoded contents must not enter label parsing again.
    let has_visible_text = top.is_finite();
    let bbox_y = if has_visible_text { top } else { 0.0 };
    let metrics = TextMeasure {
        width: (left + right).max(0.0),
        height: if has_visible_text {
            (bottom - top).max(0.0)
        } else {
            0.0
        },
        line_count: if has_visible_text {
            rows.len().max(1)
        } else {
            0
        },
    };
    Ok(UnifiedTextMeasure {
        metrics,
        render_plan: C4UnifiedTextRows {
            rows,
            bbox_x: -left,
            bbox_y,
        },
    })
}

fn c4_source_word_lines(text: &str) -> Vec<Vec<String>> {
    // Mermaid's nonMarkdownToLines treats literal `\\n`, actual newlines and `<br>` variants as
    // explicit line boundaries before tokenizing each trimmed line.
    merman_render_core::text::split_html_br_lines(text)
        .into_iter()
        .flat_map(|line| line.split("\\n"))
        .flat_map(|line| line.split('\n'))
        .map(|line| {
            merman_render_core::text::non_markdown_svg_words(line.trim())
                .map(str::to_string)
                .collect()
        })
        .collect()
}

fn c4_visible_row(row: &[String]) -> String {
    let mut visible = String::new();
    for (index, word) in row.iter().enumerate() {
        if index > 0 {
            visible.push(' ');
        }
        let decoded = decode_svg_text_content_entities(word);
        visible.push_str(decoded.as_ref());
    }
    visible
}

struct C4WrapProbe<'a> {
    measurer: &'a dyn TextMeasurer,
    style: &'a TextStyle,
    work: &'a OperationWorkMeter,
    max_width: f64,
    builtin_width: bool,
}

impl C4WrapProbe<'_> {
    fn fits(&self, candidate: &str) -> Result<bool> {
        self.work.charge(candidate.len().saturating_add(1))?;
        self.measure_fits(candidate)
    }

    fn measure_fits(&self, visible: &str) -> Result<bool> {
        let width = self
            .measurer
            .measure_svg_text_computed_length_px(visible, self.style);
        self.work.checkpoint(OperationPhase::Layout)?;
        Ok(width <= self.max_width)
    }
}

fn c4_fitting_prefix(
    count: usize,
    monotonic: bool,
    mut fits: impl FnMut(usize) -> Result<bool>,
) -> Result<usize> {
    if !monotonic {
        for end in 1..=count {
            if !fits(end)? {
                return Ok(end - 1);
            }
        }
        return Ok(count);
    }

    let mut low = 0;
    let mut high = 1;
    while high <= count && fits(high)? {
        low = high;
        if low == count {
            return Ok(low);
        }
        high = high.saturating_mul(2).min(count);
    }
    while high - low > 1 {
        let middle = low + (high - low) / 2;
        if fits(middle)? {
            low = middle;
        } else {
            high = middle;
        }
    }
    Ok(low)
}

fn c4_split_long_word(word: String, probe: &C4WrapProbe<'_>) -> Result<Vec<String>> {
    probe.work.charge(word.len().saturating_add(1))?;
    let mut boundaries = Vec::new();
    for (offset, _) in word.grapheme_indices(true) {
        probe.work.checkpoint(OperationPhase::Layout)?;
        boundaries.push(offset);
    }
    boundaries.push(word.len());
    if boundaries.len() <= 1 {
        return Ok(vec![word]);
    }

    let unchanged = matches!(decode_svg_text_content_entities(&word), Cow::Borrowed(_));
    let monotonic = probe.builtin_width && unchanged;
    let mut chunks = Vec::new();
    let mut start = 0;
    while start + 1 < boundaries.len() {
        let count = boundaries.len() - start - 1;
        let fit = c4_fitting_prefix(count, monotonic, |length| {
            let candidate = &word[boundaries[start]..boundaries[start + length]];
            if unchanged {
                probe.fits(candidate)
            } else {
                probe.work.charge(candidate.len().saturating_add(1))?;
                let visible = decode_svg_text_content_entities(candidate);
                probe.measure_fits(visible.as_ref())
            }
        })?;
        let end = start + fit.max(1);
        chunks.push(word[boundaries[start]..boundaries[end]].to_string());
        start = end;
    }
    Ok(chunks)
}

fn c4_word_ranges_align_with_graphemes(visible: &str, ranges: &[Range<usize>]) -> bool {
    let mut boundaries = visible
        .grapheme_indices(true)
        .map(|(offset, _)| offset)
        .chain(std::iter::once(visible.len()))
        .peekable();
    ranges
        .iter()
        .flat_map(|range| [range.start, range.end])
        .all(|offset| {
            while boundaries.peek().is_some_and(|&boundary| boundary < offset) {
                boundaries.next();
            }
            boundaries.peek() == Some(&offset)
        })
}

fn c4_wrap_source_word_lines(
    source_lines: Vec<Vec<String>>,
    wrap: bool,
    probe: &C4WrapProbe<'_>,
) -> Result<Vec<C4TextRowLayout>> {
    if !wrap || !probe.max_width.is_finite() || probe.max_width <= 0.0 {
        return Ok(source_lines
            .into_iter()
            .map(|words| C4TextRowLayout {
                words,
                reserved_x: None,
            })
            .collect());
    }

    let mut wrapped = Vec::new();
    let mut visible = String::new();
    let mut ranges = Vec::new();
    let mut scratch = String::new();
    for mut words in source_lines {
        probe.work.checkpoint(OperationPhase::Layout)?;
        visible.clear();
        ranges.clear();
        for word in &words {
            probe.work.checkpoint(OperationPhase::Layout)?;
            if !ranges.is_empty() {
                visible.push(' ');
            }
            let start = visible.len();
            visible.push_str(&decode_svg_text_content_entities(word));
            ranges.push(start..visible.len());
        }
        if words.is_empty() || probe.measure_fits(&visible)? {
            wrapped.push(C4TextRowLayout {
                words,
                reserved_x: None,
            });
            continue;
        }

        let monotonic = if probe.builtin_width {
            probe.work.charge(visible.len().saturating_add(1))?;
            c4_word_ranges_align_with_graphemes(&visible, &ranges)
        } else {
            false
        };
        let mut start = 0;
        let mut tail: Option<String> = None;
        while start < words.len() {
            let word_start = ranges[start].start;
            scratch.clear();
            let tail_len = if let Some(tail_word) = &tail {
                probe.work.charge(tail_word.len().saturating_add(1))?;
                scratch.push_str(&decode_svg_text_content_entities(tail_word));
                scratch.push(' ');
                scratch.len()
            } else {
                0
            };
            let count = c4_fitting_prefix(words.len() - start, monotonic, |length| {
                let end = ranges[start + length - 1].end;
                let candidate = if tail_len == 0 {
                    &visible[word_start..end]
                } else {
                    let needed = tail_len + end - word_start;
                    if needed > scratch.len() {
                        probe.work.charge(needed - scratch.len())?;
                        scratch.push_str(&visible[word_start + (scratch.len() - tail_len)..end]);
                    }
                    &scratch[..needed]
                };
                let fits = probe.fits(candidate)?;
                if !fits && !probe.builtin_width && start == 0 && length == 1 {
                    return probe.fits(candidate);
                }
                Ok(fits)
            })?;
            if count == 0 && tail.is_none() {
                let mut chunks = c4_split_long_word(std::mem::take(&mut words[start]), probe)?;
                tail = chunks.pop();
                wrapped.extend(chunks.into_iter().map(|chunk| C4TextRowLayout {
                    words: vec![chunk],
                    reserved_x: None,
                }));
                start += 1;
            } else {
                let end = start + count;
                wrapped.push(C4TextRowLayout {
                    words: tail
                        .take()
                        .into_iter()
                        .chain(words[start..end].iter_mut().map(std::mem::take))
                        .collect(),
                    reserved_x: None,
                });
                start = end;
            }
        }
        if let Some(word) = tail {
            wrapped.push(C4TextRowLayout {
                words: vec![word],
                reserved_x: None,
            });
        }
    }

    if wrapped.is_empty() {
        wrapped.push(C4TextRowLayout {
            words: Vec::new(),
            reserved_x: None,
        });
    }
    Ok(wrapped)
}

mod layout;
mod preparation;
#[cfg(feature = "layout-shoal")]
mod routed;
#[cfg(feature = "layout-shoal")]
mod routed_text;
mod svg;
mod text_paint;
mod typography;
#[cfg(feature = "layout-shoal")]
pub use layout::{
    C4Measurement, measure_c4_relation, measure_c4_shape, prepare_c4_boundary_layout,
};
pub use preparation::{C4Preparation, C4PreparedArtifact};
#[cfg(feature = "layout-shoal")]
#[doc(hidden)]
pub use routed::{C4PaintedShaft, C4ShaftSegment, C4ShoalSvgRoutes};
#[cfg(feature = "layout-shoal")]
pub use routed::{C4RoutedBoundaryTitle, C4RoutedGeometry, C4RoutedRelation};
#[cfg(feature = "layout-shoal")]
pub use routed_text::{
    CLASSIC_SHAFT_OUTLINE_WIDTH, SHAFT_CLEARANCE, measure_c4_relation_label, title_ink,
};
pub use svg::{C4SvgContext, render_c4_diagram_svg_typed};
pub use typography::C4TypographyThemePlan;

#[cfg(test)]
fn test_config(value: Value) -> merman_model::presentation::PresentationConfig {
    use merman_model::resources::{InputResourcePolicy, ResourceProfile};

    merman_model::presentation::PresentationConfig::from_config_controlled(
        merman_model::MermaidConfig::from_value(value),
        &InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput),
        &merman_model::OperationControl::new(),
    )
    .unwrap()
    .unwrap()
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use merman_model::{OperationControl, OperationPhase};

    use merman_render_core::resources::{
        OperationWorkMeter, RenderResourcePolicy, ResourceLimitId,
    };
    use merman_render_core::text::{
        DeterministicTextMeasurer, TextMeasurer, TextMetrics,
        measurement::{TextMeasurementPhase, TextMeasurementPolicy, TextMeasurementSession},
    };

    use super::{
        TextStyle, UnifiedTextMeasure, c4_visible_row, measure_c4_unified_text_with_work,
        prepare_c4_legacy_text,
    };

    fn measure_c4_unified_text(
        measurer: &dyn TextMeasurer,
        text: &str,
        style: &TextStyle,
        wrap: bool,
        width: f64,
    ) -> UnifiedTextMeasure {
        let work = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        measure_c4_unified_text_with_work(measurer, text, style, wrap, width, &work).unwrap()
    }

    struct C4ProbeMeasurer;

    impl TextMeasurer for C4ProbeMeasurer {
        fn measure(&self, _text: &str, _style: &TextStyle) -> TextMetrics {
            TextMetrics {
                width: 0.0,
                height: 0.0,
                line_count: 3,
            }
        }

        fn measure_svg_simple_text_bbox_width_px(&self, _text: &str, style: &TextStyle) -> f64 {
            if style.font_family.as_deref() == Some("sans-serif") {
                80.0
            } else {
                120.0
            }
        }

        fn measure_svg_simple_text_bbox_height_px(&self, _text: &str, _style: &TextStyle) -> f64 {
            19.0
        }
    }

    #[test]
    fn c4_unwrapped_text_consumes_shared_mermaid_dimensions() {
        let measured = prepare_c4_legacy_text(
            &C4ProbeMeasurer,
            "configured text",
            &TextStyle::default(),
            false,
            Some(500.0),
            &OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input()),
        )
        .unwrap();

        assert_eq!(measured.width, 120.0);
        assert_eq!(measured.height, 19.0);
        assert_eq!(measured.line_count, 1);
    }

    #[test]
    fn c4_wrapped_text_uses_shared_dimensions_for_its_actual_common_rows() {
        let measured = prepare_c4_legacy_text(
            &C4ProbeMeasurer,
            "First</br>Second",
            &TextStyle::default(),
            true,
            Some(200.0),
            &OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input()),
        )
        .unwrap();

        assert_eq!(measured.width, 200.0);
        assert_eq!(measured.height, 38.0);
        assert_eq!(measured.line_count, 2);
        assert_eq!(measured.text, "First</br>Second");
    }

    #[derive(Default)]
    struct C4LegacyProbeMeasurer {
        probes: Cell<usize>,
        cancel: Option<OperationControl>,
    }

    impl TextMeasurer for C4LegacyProbeMeasurer {
        fn measure(&self, _text: &str, _style: &TextStyle) -> TextMetrics {
            panic!("legacy C4 must use the calculateTextDimensions measurement operation");
        }

        fn measure_mermaid_calculate_text_dimensions(
            &self,
            text: &str,
            style: &TextStyle,
        ) -> TextMetrics {
            self.probes.set(self.probes.get() + 1);
            if let Some(control) = &self.cancel {
                control.cancel();
            }
            let sans = style.font_family.as_deref() == Some("sans-serif");
            TextMetrics {
                width: text.chars().filter(|ch| *ch != '\u{200b}').count() as f64
                    * if sans { 2.0 } else { 1.0 },
                height: if sans { 10.0 } else { 8.0 },
                line_count: 1,
            }
        }
    }

    #[test]
    fn c4_legacy_wrap_uses_the_shared_dual_font_probe_and_retains_its_rows() {
        let measured = prepare_c4_legacy_text(
            &C4LegacyProbeMeasurer::default(),
            "Alpha Beta Gamma",
            &TextStyle::default(),
            true,
            Some(14.0),
            &OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input()),
        )
        .unwrap();

        assert_eq!(measured.text, "Alpha<br/>Beta<br/>Gamma");
        assert_eq!(measured.line_count, 3);
        assert_eq!(measured.width, 14.0);
        assert_eq!(measured.height, 30.0);
    }

    #[test]
    fn c4_relationship_wrap_width_uses_the_shared_probe_before_preparing_rows() {
        let measured = prepare_c4_legacy_text(
            &C4LegacyProbeMeasurer::default(),
            "Alpha Beta",
            &TextStyle::default(),
            true,
            None,
            &OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input()),
        )
        .unwrap();
        assert_eq!(measured.text, "Alpha<br/>Beta");
        assert_eq!(measured.line_count, 2);
        assert_eq!(measured.width, 20.0);
        assert_eq!(measured.height, 20.0);
    }

    #[test]
    fn c4_legacy_empty_rows_keep_the_upstream_wrapped_height_distinction() {
        for wrap in [false, true] {
            let measured = prepare_c4_legacy_text(
                &C4LegacyProbeMeasurer::default(),
                "A</br></br>B",
                &TextStyle::default(),
                wrap,
                Some(100.0),
                &OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input()),
            )
            .unwrap();
            assert_eq!(measured.line_count, 3);
            assert_eq!(measured.height, if wrap { 30.0 } else { 20.0 });
            assert_eq!(measured.text, "A</br></br>B");
        }
    }

    #[test]
    fn c4_legacy_long_word_work_is_charged_before_each_growing_probe() {
        let text = "W".repeat(4096);
        let measurer = C4LegacyProbeMeasurer::default();
        let work = OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 20_000)
                .unwrap(),
        );
        let error = prepare_c4_legacy_text(
            &measurer,
            &text,
            &TextStyle::default(),
            true,
            Some(4096.0),
            &work,
        )
        .unwrap_err();
        assert!(matches!(
            error,
            merman_render_core::Error::ResourceLimitExceeded(error) if error.limit == "max_layout_work_units"
        ));
        assert!(measurer.probes.get() > 0 && measurer.probes.get() < text.len());
        assert_eq!(
            work.checkpoint(OperationPhase::Emit).unwrap_err(),
            work.charge(1).unwrap_err(),
            "the wrapping failure remains the operation's sticky terminal"
        );
    }

    #[test]
    fn c4_legacy_wrap_cancellation_stops_before_the_next_font_or_candidate() {
        let control = OperationControl::new();
        let measurer = C4LegacyProbeMeasurer {
            cancel: Some(control.clone()),
            ..Default::default()
        };
        let work = OperationWorkMeter::new_with_control(
            RenderResourcePolicy::unbounded_for_trusted_input(),
            control,
        );
        let error = prepare_c4_legacy_text(
            &measurer,
            &"W".repeat(4096),
            &TextStyle::default(),
            true,
            Some(10.0),
            &work,
        )
        .unwrap_err();
        assert!(matches!(
            error,
            merman_render_core::Error::Cancelled(error) if error.phase == OperationPhase::Layout
        ));
        assert_eq!(measurer.probes.get(), 1);
    }

    struct C4UnifiedWrapProbeMeasurer;

    impl TextMeasurer for C4UnifiedWrapProbeMeasurer {
        fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
            let width_per_character = if style.font_weight.as_deref() == Some("bold") {
                8.0
            } else {
                7.0
            };
            let lines = text.lines().collect::<Vec<_>>();
            TextMetrics {
                width: lines
                    .iter()
                    .map(|line| line.chars().count() as f64 * width_per_character)
                    .fold(0.0, f64::max),
                height: lines.len().max(1) as f64 * 20.0,
                line_count: lines.len().max(1),
            }
        }
    }

    #[test]
    fn c4_unified_text_wraps_before_inheriting_final_section_weight() {
        let style = TextStyle {
            font_weight: Some("bold".to_string()),
            ..TextStyle::default()
        };
        let measured = measure_c4_unified_text(
            &C4UnifiedWrapProbeMeasurer,
            "Mainframe Banking System",
            &style,
            true,
            176.0,
        );

        assert_eq!(measured.metrics.line_count, 1);
        assert_eq!(measured.render_plan.rows.len(), 1);
        assert!(measured.metrics.width > 176.0);
    }
    #[test]
    fn c4_prepared_entity_row_is_measured_without_reinterpreting_literal_breaks() {
        let measurer = merman_render_core::text::DeterministicTextMeasurer {
            char_width_factor: 1.0,
            ..Default::default()
        };
        let style = TextStyle {
            font_size: 10.0,
            ..Default::default()
        };
        let measured = measure_c4_unified_text(&measurer, "A&lt;br/&gt;B", &style, false, 500.0);
        assert_eq!(measured.render_plan.rows.len(), 1);
        assert_eq!(measured.metrics.line_count, 1);
        assert_eq!(measured.metrics.height, 11.0);
        assert_eq!(measured.metrics.width, 70.0);
    }

    #[test]
    fn c4_unified_long_words_use_visible_prefixes_and_keep_the_tail_line_open() {
        let measurer = merman_render_core::text::DeterministicTextMeasurer {
            char_width_factor: 1.0,
            ..Default::default()
        };
        let style = TextStyle {
            font_size: 10.0,
            ..Default::default()
        };
        // Pinned splitText.ts checks each prefix through createText's entity decoder and
        // retries the remaining suffix as an ordinary word before consuming the next word.
        for (text, expected) in [
            ("A&amp;BCDEFGHIJKLMNO", vec!["A&BCDE", "FGHIJK", "LMNO"]),
            ("ABCDEFGHIJ K", vec!["ABCDEF", "GHIJ K"]),
        ] {
            let measured = measure_c4_unified_text(&measurer, text, &style, true, 60.0);
            let rows = measured
                .render_plan
                .rows
                .iter()
                .map(|row| super::c4_visible_row(&row.words))
                .collect::<Vec<_>>();
            assert_eq!(rows, expected, "{text}");
            assert_eq!(measured.metrics.line_count, expected.len());
            assert_eq!(measured.metrics.width, 60.0);
            assert_eq!(measured.metrics.height, expected.len() as f64 * 11.0);
        }
    }

    #[test]
    fn c4_unified_explicit_source_rows_survive_auto_wrap_settings() {
        let measurer = merman_render_core::text::DeterministicTextMeasurer {
            char_width_factor: 1.0,
            ..Default::default()
        };
        let style = TextStyle {
            font_size: 10.0,
            ..Default::default()
        };
        for wrap in [false, true] {
            for text in ["Alice\\nSmith", "Alice\nSmith", "Alice<br/>Smith"] {
                let measured = measure_c4_unified_text(&measurer, text, &style, wrap, 500.0);
                let rows = measured
                    .render_plan
                    .rows
                    .iter()
                    .map(|row| super::c4_visible_row(&row.words))
                    .collect::<Vec<_>>();
                assert_eq!(rows, ["Alice", "Smith"], "wrap={wrap} text={text:?}");
                assert_eq!(measured.metrics.line_count, 2);
                assert_eq!(measured.metrics.height, 22.0);
                assert_eq!(measured.metrics.width, 50.0);
            }
        }
    }

    #[test]
    fn c4_source_breaks_preserve_empty_rows_and_do_not_manufacture_html_tags() {
        let rows = super::c4_source_word_lines("\\nA\\n\nB<br\n/>C<br>\\n");
        let visible = rows
            .iter()
            .map(|row| super::c4_visible_row(row))
            .collect::<Vec<_>>();
        assert_eq!(visible, ["", "A", "", "B", "C", "", ""]);

        let malformed = super::c4_source_word_lines("A<br\\n/>B");
        let visible = malformed
            .iter()
            .map(|row| super::c4_visible_row(row))
            .collect::<Vec<_>>();
        assert_eq!(visible, ["A br", "/ B"]);
    }

    #[test]
    fn c4_builtin_wrap_preserves_expected_source_words_at_each_break() {
        let work = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let session = TextMeasurementSession::new(TextMeasurementPolicy::deterministic());
        let routed = session.routed(&work, TextMeasurementPhase::Layout, None);
        let style = TextStyle {
            font_size: 10.0,
            ..Default::default()
        };

        for (text, width, expected) in [
            ("aa aa aa", 22.0, &[&["aa", "aa"][..], &["aa"]][..]),
            ("A&amp; B", 12.0, &[&["A&amp;"], &["B"]]),
            ("&amp;WW", 18.0, &[&["&a"], &["mp;"], &["WW"]]),
            ("ABCDEFGHIJ K", 40.0, &[&["ABCDEF"], &["GHIJ", "K"]]),
            ("👩‍🔬🇨🇳 e\u{301}", 12.0, &[&["👩‍🔬"], &["🇨🇳"], &["e\u{301}"]]),
            ("a \u{301}b", 6.0, &[&["a"], &["\u{301}b"]]),
            (
                "a<br><br>WWWW W\\nWWWW W",
                18.0,
                &[
                    &["a"],
                    &[],
                    &["WW"],
                    &["WW"],
                    &["W"],
                    &["WW"],
                    &["WW"],
                    &["W"],
                ],
            ),
        ] {
            let actual =
                measure_c4_unified_text_with_work(&routed, text, &style, true, width, &work)
                    .unwrap();
            let words = actual
                .render_plan
                .rows
                .iter()
                .map(|row| row.words.as_slice())
                .collect::<Vec<_>>();
            assert_eq!(words, expected, "{text:?}, {width}");
        }
    }

    #[test]
    fn c4_wrap_large_zero_width_labels_preserves_rows_with_bounded_probe_work() {
        let style = TextStyle {
            font_size: 10.0,
            ..Default::default()
        };
        let session = TextMeasurementSession::new(TextMeasurementPolicy::deterministic());
        let word_prefix = "\u{200b}".repeat(50_000);
        let words_prefix = "\u{200b} ".repeat(50_000);
        let word_width = 10.0;
        let words_width = DeterministicTextMeasurer::default()
            .measure_svg_text_computed_length_px(words_prefix.trim_end(), &style)
            + 1.0;
        for (text, width, expected_first, expected_second) in [
            (
                format!("{word_prefix}WW"),
                word_width,
                format!("{word_prefix}W"),
                "W",
            ),
            (
                format!("{words_prefix}WW"),
                words_width,
                words_prefix.trim_end().to_owned(),
                "WW",
            ),
        ] {
            let maximum_work = text.len() * 48;
            let work = OperationWorkMeter::new(
                RenderResourcePolicy::unbounded_for_trusted_input()
                    .with_limit(ResourceLimitId::MaxLayoutWorkUnits, maximum_work)
                    .unwrap(),
            );
            let measurer = session.routed(&work, TextMeasurementPhase::Layout, None);
            let measured =
                measure_c4_unified_text_with_work(&measurer, &text, &style, true, width, &work)
                    .unwrap();
            let rows = measured
                .render_plan
                .rows
                .iter()
                .map(|row| c4_visible_row(&row.words))
                .collect::<Vec<_>>();
            assert_eq!(rows, [expected_first.as_str(), expected_second]);
            assert!(work.used() < maximum_work);
        }
    }

    struct C4HostWidthProbe<'a> {
        cancel_on: Option<(&'a OperationControl, &'a str)>,
        calls: Cell<usize>,
    }

    impl TextMeasurer for C4HostWidthProbe<'_> {
        fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
            DeterministicTextMeasurer::default().measure(text, style)
        }

        fn measure_svg_text_computed_length_px(&self, text: &str, _: &TextStyle) -> f64 {
            self.calls.set(self.calls.get() + 1);
            if let Some((control, prefix)) = self.cancel_on
                && text == prefix
            {
                control.cancel();
            }
            match text {
                "AB" | "ABCDE" | "A B" | "A B C D" => 100.0,
                _ => text
                    .chars()
                    .filter(|&character| character != '\u{200b}')
                    .count() as f64,
            }
        }
    }

    #[test]
    fn c4_opaque_wrap_stops_at_first_overflow_even_if_later_prefixes_fit() {
        let measurer = C4HostWidthProbe {
            cancel_on: None,
            calls: Cell::new(0),
        };
        for (text, expected) in [("ABCDE", ["A", "BCDE"]), ("A B C D", ["A", "B C D"])] {
            let measured =
                measure_c4_unified_text(&measurer, text, &TextStyle::default(), true, 5.0);
            let rows = measured
                .render_plan
                .rows
                .iter()
                .map(|row| c4_visible_row(&row.words))
                .collect::<Vec<_>>();
            assert_eq!(rows, expected);
        }
    }

    #[test]
    fn c4_large_zero_width_label_probes_observe_cancellation_and_limits() {
        for (prefix, cancelled_prefix, calls_before_stop) in [
            ("\u{200b}", "\u{200b}\u{200b}", 5),
            ("\u{200b} ", "\u{200b} \u{200b}", 3),
        ] {
            let text = format!("{}WW", prefix.repeat(50_000));
            let control = OperationControl::new();
            let work = OperationWorkMeter::new_with_control(
                RenderResourcePolicy::unbounded_for_trusted_input(),
                control.clone(),
            );
            let measurer = C4HostWidthProbe {
                cancel_on: Some((&control, cancelled_prefix)),
                calls: Cell::new(0),
            };
            let error = measure_c4_unified_text_with_work(
                &measurer,
                &text,
                &TextStyle::default(),
                true,
                1.5,
                &work,
            )
            .unwrap_err();
            assert!(
                matches!(error, merman_render_core::Error::Cancelled(error) if error.phase == OperationPhase::Layout)
            );
            assert_eq!(measurer.calls.get(), calls_before_stop);

            let work_limit = if prefix.ends_with(' ') {
                text.len() * 2
            } else {
                3 * (text.len() + 1) + 10_000
            };
            let work = OperationWorkMeter::new(
                RenderResourcePolicy::unbounded_for_trusted_input()
                    .with_limit(ResourceLimitId::MaxLayoutWorkUnits, work_limit)
                    .unwrap(),
            );
            let measurer = C4HostWidthProbe {
                cancel_on: None,
                calls: Cell::new(0),
            };
            let width = if prefix.ends_with(' ') { 49_999.5 } else { 1.5 };
            let error = measure_c4_unified_text_with_work(
                &measurer,
                &text,
                &TextStyle::default(),
                true,
                width,
                &work,
            )
            .unwrap_err();
            assert!(
                matches!(error, merman_render_core::Error::ResourceLimitExceeded(error) if error.limit == "max_layout_work_units")
            );
            assert!(measurer.calls.get() > calls_before_stop && measurer.calls.get() < 500);
        }
    }

    #[test]
    fn c4_entity_prefix_work_is_charged_before_decoding_the_next_candidate() {
        struct EntityProbe(RefCell<Vec<String>>);

        impl TextMeasurer for EntityProbe {
            fn measure(&self, _: &str, _: &TextStyle) -> TextMetrics {
                unreachable!("only computed lengths are probed during splitting")
            }

            fn measure_svg_text_computed_length_px(&self, text: &str, _: &TextStyle) -> f64 {
                self.0.borrow_mut().push(text.to_owned());
                1.0
            }
        }

        let word = "&amp;WW";
        let admitted_work = word.len() + 1 + (2..=6).sum::<usize>();
        let work = OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, admitted_work)
                .unwrap(),
        );
        let measurer = EntityProbe(RefCell::default());
        let probe = super::C4WrapProbe {
            measurer: &measurer,
            style: &TextStyle::default(),
            work: &work,
            max_width: 100.0,
            builtin_width: false,
        };
        let error = super::c4_split_long_word(word.to_owned(), &probe).unwrap_err();
        assert!(
            matches!(error, merman_render_core::Error::ResourceLimitExceeded(error)
            if error.limit == "max_layout_work_units" && error.actual == admitted_work + 7)
        );
        assert_eq!(work.used(), admitted_work);
        assert_eq!(measurer.0.into_inner(), ["&", "&a", "&am", "&amp", "&"]);
    }
}
