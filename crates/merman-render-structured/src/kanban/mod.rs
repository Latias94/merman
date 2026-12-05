//! Layout, prepared labels, and complete SVG emission for Kanban boards.

use std::{ops::Range, sync::Arc};

use merman_model::{families::kanban::KanbanDiagramRenderModel, presentation::PresentationConfig};
#[cfg(test)]
use merman_render_core::resources::RenderResourcePolicy;
use merman_render_core::{
    Bounds, Error, Result,
    layout_work::OperationLayoutWorkControl,
    resources::{OperationWorkMeter, PreparedTextRetainedReservation},
    svg_css::PreparedCommonCss,
    svg_security::{
        MermaidNavigationSecurity, SerializedMermaidNavigationHref, prepare_mermaid_navigation_href,
    },
    svg_xml::prepared_fragment::{FragmentEvent, visit as visit_prepared_fragment},
    text::{
        TextMeasurer, TextMetrics, TextStyle, WrapMode,
        inline_html::{MermaidMarkdownWordType, SvgTextEntityMode},
        is_html_collapsible_ascii_whitespace, measure_xhtml_label_fragment_with_terminal_fonts,
        mermaid_markdown_to_xhtml_label_fragment, mermaid_xhtml_label_text_content,
        trim_html_collapsible_ascii_whitespace, wrap_markdown_word_lines,
    },
    theme_svg::elevation,
};
use merman_theme_contract::v2::FamilyTheme;

#[cfg(feature = "native-compact")]
mod compact;
mod config;
mod css_binding;
mod model;
mod native_theme;
mod svg;

#[cfg(feature = "native-compact")]
pub use compact::with_kanban_compact_scene;
use config::{KanbanPreparationSettings, KanbanTicketSettings};
use css_binding::KanbanCssBinding;
pub use model::{KanbanDiagramLayout, KanbanItemLayout, KanbanSectionLayout};
use native_theme::{KanbanNativeStyle, task_body};
pub use svg::{KanbanSvgContext, render_kanban_diagram_svg};

pub(crate) const KANBAN_SECTION_LABEL_HEIGHT_BASELINE_PX: f64 = 25.0;
pub(crate) const KANBAN_SECTION_PADDING_PX: f64 = 10.0;
pub(crate) const KANBAN_LABEL_FOREIGN_OBJECT_HEIGHT_PX: f64 = 24.0;
pub(crate) const KANBAN_ITEM_LABEL_PADDING_Y_PX: f64 = 10.0;
const KANBAN_NATIVE_COLUMN_ACCENT_WIDTH_PX: f64 = 3.0;
const KANBAN_NATIVE_COLUMN_TITLE_INSET_PX: f64 =
    KANBAN_NATIVE_COLUMN_ACCENT_WIDTH_PX + KANBAN_SECTION_PADDING_PX / 2.0;
const KANBAN_DETAIL_LABEL_MEASUREMENT_PASSES: usize = 2;
const MERMAID_TASK_RADIUS_PX: f64 = 5.0;

pub(crate) struct KanbanMarkdown<'a> {
    sanitize_config: &'a PresentationConfig,
    auto_wrap: bool,
}

impl<'a> KanbanMarkdown<'a> {
    pub(crate) fn new(effective_config: &'a PresentationConfig, auto_wrap: bool) -> Self {
        Self {
            sanitize_config: effective_config,
            auto_wrap,
        }
    }

    pub(crate) fn render(&self, raw: &str) -> String {
        let sanitized =
            merman_markup::sanitize::sanitize_text(raw, self.sanitize_config.as_config());
        mermaid_markdown_to_xhtml_label_fragment(&sanitized, self.auto_wrap)
    }

    pub(crate) fn measure_html(
        &self,
        measurer: &dyn TextMeasurer,
        html: &str,
        style: &TextStyle,
        max_width: Option<f64>,
    ) -> TextMetrics {
        // HTML rem lengths use the document's default root, independently of the diagram size.
        measure_xhtml_label_fragment_with_terminal_fonts(measurer, html, style, max_width, 16.0)
    }
}

/// Prepared geometry, paint, and XHTML with their operation-owned retained-text lease.
#[derive(Debug)]
pub struct KanbanPreparedArtifact {
    layout: KanbanDiagramLayout,
    adaptation: Option<(f64, f64)>,
    sections: Vec<KanbanPreparedLabel>,
    items: Vec<KanbanPreparedItem>,
    appearance: KanbanAppearance,
    _retained_text: Option<PreparedTextRetainedReservation>,
}

#[derive(Debug)]
#[allow(
    clippy::large_enum_variant,
    reason = "The family artifact is already boxed. The inline Mermaid binding avoids another allocation."
)]
pub(crate) enum KanbanAppearance {
    Mermaid(KanbanCssBinding),
    Native(Box<KanbanNativeStyle>),
}

impl KanbanPreparedArtifact {
    fn with_retained_text_accounting(
        mut self,
        work_meter: &Arc<OperationWorkMeter>,
    ) -> Result<Self> {
        let payloads = self
            .sections
            .iter()
            .map(KanbanPreparedLabel::retained_bytes)
            .chain(self.items.iter().flat_map(|item| {
                [
                    item.title.retained_bytes(),
                    item.ticket.retained_bytes(),
                    item.assigned.retained_bytes(),
                    item.ticket_link
                        .as_ref()
                        .filter(|link| link._retained_text.is_none())
                        .and_then(|link| link.href.as_ref())
                        .map_or(0, |href| href.as_serialized_str().len()),
                ]
            }));
        // Vec capacities include inline String, geometry, and ticket-link slots.
        // The artifact owns the reservation and all prepared labels and serialized hrefs.
        // Hrefs use Box<str>, so their lengths cover the complete retained string allocations.
        let owner_bytes = std::mem::size_of::<Self>()
            .saturating_add(
                self.sections
                    .capacity()
                    .saturating_mul(std::mem::size_of::<KanbanPreparedLabel>()),
            )
            .saturating_add(
                self.items
                    .capacity()
                    .saturating_mul(std::mem::size_of::<KanbanPreparedItem>()),
            );
        let bytes = payloads.fold(owner_bytes, usize::saturating_add);
        let work = OperationLayoutWorkControl::new(Arc::clone(work_meter));
        self._retained_text = Some(work.reserve_prepared_text_retained_bytes(bytes)?);
        Ok(self)
    }

    /// Returns the requested and observed widths for an adapted board.
    pub const fn fit_width_observation(&self) -> Option<(f64, f64)> {
        self.adaptation
    }

    pub(crate) const fn appearance(&self) -> &KanbanAppearance {
        &self.appearance
    }

    pub fn layout(&self) -> &KanbanDiagramLayout {
        &self.layout
    }

    pub(crate) fn render_parts(
        &self,
    ) -> (
        &KanbanDiagramLayout,
        &[KanbanPreparedLabel],
        &[KanbanPreparedItem],
    ) {
        (&self.layout, &self.sections, &self.items)
    }
}

#[derive(Debug)]
pub(crate) struct KanbanPreparedLabel {
    pub(crate) geometry: KanbanPreparedLabelGeometry,
    content: KanbanLabelContent,
    #[cfg(feature = "native-compact")]
    compact_plain: bool,
}

#[derive(Debug)]
enum KanbanLabelContent {
    Html(String),
    Svg(Vec<String>),
}

impl KanbanPreparedLabel {
    fn retained_bytes(&self) -> usize {
        match &self.content {
            KanbanLabelContent::Html(html) => html.capacity(),
            KanbanLabelContent::Svg(lines) => lines.iter().map(String::capacity).fold(
                lines
                    .capacity()
                    .saturating_mul(std::mem::size_of::<String>()),
                usize::saturating_add,
            ),
        }
    }

    pub(crate) fn html(&self) -> &str {
        match &self.content {
            KanbanLabelContent::Html(html) => html,
            KanbanLabelContent::Svg(_) => "",
        }
    }

    pub(crate) fn svg_lines(&self) -> &[String] {
        match &self.content {
            KanbanLabelContent::Html(_) => &[],
            KanbanLabelContent::Svg(lines) => lines,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct KanbanPreparedLabelGeometry {
    pub(crate) content_height: f64,
    pub(crate) foreign_object_width: f64,
    pub(crate) wrapped: bool,
}

impl KanbanPreparedLabelGeometry {
    pub(crate) fn empty() -> Self {
        Self {
            content_height: 0.0,
            foreign_object_width: 0.0,
            wrapped: false,
        }
    }
}

#[derive(Debug)]
pub(crate) struct KanbanPreparedItem {
    pub(crate) title: KanbanPreparedLabel,
    pub(crate) ticket: KanbanPreparedLabel,
    pub(crate) assigned: KanbanPreparedLabel,
    pub(crate) ticket_link: Option<KanbanPreparedTicketLink>,
    pub(crate) native_svg: bool,
}

pub(crate) struct KanbanItemLabelPositions {
    pub(crate) left_x: f64,
    pub(crate) right_x: f64,
    pub(crate) title_y: f64,
    pub(crate) details_y: f64,
}

impl KanbanPreparedItem {
    pub(crate) fn label_positions(&self, item: &KanbanItemLayout) -> KanbanItemLabelPositions {
        let detail_height = self
            .ticket
            .geometry
            .content_height
            .max(self.assigned.geometry.content_height)
            .max(0.0);
        let height_adjustment = if self.native_svg {
            detail_height
        } else {
            detail_height / 2.0
        };
        let (title_y, details_y) = if self.native_svg {
            let height = self.title.geometry.content_height
                + 2.0 * KANBAN_ITEM_LABEL_PADDING_Y_PX
                + detail_height;
            let title_y = -height / 2.0 + KANBAN_ITEM_LABEL_PADDING_Y_PX;
            (title_y, title_y + self.title.geometry.content_height)
        } else {
            (
                -height_adjustment - self.title.geometry.content_height / 2.0,
                -height_adjustment + self.title.geometry.content_height / 2.0,
            )
        };
        KanbanItemLabelPositions {
            left_x: -item.width / 2.0 + KANBAN_SECTION_PADDING_PX,
            right_x: item.width / 2.0
                - KANBAN_SECTION_PADDING_PX
                - self.assigned.geometry.foreign_object_width,
            title_y,
            details_y,
        }
    }
}

#[derive(Debug)]
pub(crate) struct KanbanPreparedTicketLink {
    pub(crate) href: Option<SerializedMermaidNavigationHref>,
    _retained_text: Option<PreparedTextRetainedReservation>,
}

#[derive(Clone, Copy)]
struct TicketUrlPart<'a> {
    text: &'a str,
    serialized_upper_bound: usize,
}

impl<'a> TicketUrlPart<'a> {
    fn new(text: &'a str) -> Self {
        let serialized_upper_bound = text.chars().fold(0usize, |bytes, ch| {
            bytes.saturating_add(match ch {
                '\n' | '\r' | '&' | '\'' => 5,
                '\t' | '<' => 4,
                '"' => 6,
                '\u{fb02}' => 12,
                _ => ch.len_utf8(),
            })
        });
        Self {
            text,
            serialized_upper_bound,
        }
    }
}

struct FirstReplacement<'a> {
    prefix: TicketUrlPart<'a>,
    matched: Option<(TicketUrlPart<'a>, TicketUrlPart<'a>)>,
}

impl<'a> FirstReplacement<'a> {
    fn new(source: &'a str, search: &'a str) -> Self {
        if let Some((prefix, suffix)) = source.split_once(search) {
            Self {
                prefix: TicketUrlPart::new(prefix),
                matched: Some((TicketUrlPart::new(search), TicketUrlPart::new(suffix))),
            }
        } else {
            Self {
                prefix: TicketUrlPart::new(source),
                matched: None,
            }
        }
    }

    fn visit(&self, replacement: &str, mut emit: impl FnMut(TicketUrlPart<'_>)) {
        emit(self.prefix);
        let Some((matched, suffix)) = self.matched else {
            return;
        };
        let mut rest = replacement;
        while let Some((literal, after_dollar)) = rest.split_once('$') {
            emit(TicketUrlPart::new(literal));
            match after_dollar.as_bytes().first() {
                Some(b'$') => emit(TicketUrlPart::new("$")),
                Some(b'&') => emit(matched),
                Some(b'`') => emit(self.prefix),
                Some(b'\'') => emit(suffix),
                _ => {
                    emit(TicketUrlPart::new("$"));
                    rest = after_dollar;
                    continue;
                }
            }
            rest = &after_dollar[1..];
        }
        emit(TicketUrlPart::new(rest));
        emit(suffix);
    }

    fn lengths(&self, replacement: &str) -> (usize, usize) {
        let (mut expanded, mut serialized) = (0usize, 0usize);
        self.visit(replacement, |part| {
            expanded = expanded.saturating_add(part.text.len());
            serialized = serialized.saturating_add(part.serialized_upper_bound);
        });
        (expanded, serialized)
    }

    fn expand(&self, replacement: &str, expanded_bytes: usize) -> Result<String> {
        let mut result = String::new();
        result
            .try_reserve_exact(expanded_bytes)
            .map_err(|error| Error::InvalidModel {
                message: format!("Kanban ticket URL allocation failed: {error}"),
            })?;
        self.visit(replacement, |part| result.push_str(part.text));
        Ok(result)
    }
}

struct KanbanTicketTemplate<'a> {
    url: FirstReplacement<'a>,
    security: MermaidNavigationSecurity,
}

impl<'a> KanbanTicketTemplate<'a> {
    fn new(settings: KanbanTicketSettings<'a>) -> Self {
        Self {
            url: FirstReplacement::new(settings.base_url, "#TICKET#"),
            security: settings.security,
        }
    }

    fn prepare_link(
        &self,
        ticket: &str,
        work_meter: Option<&Arc<OperationWorkMeter>>,
    ) -> Result<KanbanPreparedTicketLink> {
        let (expanded, serialized_upper_bound) = self.url.lengths(ticket);
        let mut retained_text = if let Some(work_meter) = work_meter {
            work_meter.charge(expanded)?;
            Some(work_meter.reserve_prepared_text_retained_bytes(serialized_upper_bound)?)
        } else {
            None
        };
        let ticket_url = self.url.expand(ticket, expanded)?;
        let href = prepare_mermaid_navigation_href(&ticket_url, self.security);
        if let Some(reservation) = &mut retained_text {
            reservation.reconcile_downward(
                href.as_ref()
                    .map_or(0, |href| href.as_serialized_str().len()),
            );
        }
        Ok(KanbanPreparedTicketLink {
            href,
            _retained_text: retained_text,
        })
    }
}

fn prepare_kanban_ticket_link(
    template: Option<&KanbanTicketTemplate<'_>>,
    ticket: Option<&str>,
    work: Option<&Arc<OperationWorkMeter>>,
) -> Result<Option<KanbanPreparedTicketLink>> {
    template
        .zip(ticket.filter(|ticket| !ticket.is_empty()))
        .map(|(template, ticket)| template.prepare_link(ticket, work))
        .transpose()
}

#[derive(Debug)]
enum KanbanSvgFragmentPart {
    Text(Range<usize>),
    Break,
    BlockBoundary,
}

fn kanban_xhtml_text_lines(xhtml: &str) -> Result<Vec<String>> {
    let xhtml = format!("<merman-fragment>{xhtml}</merman-fragment>");
    let mut parts = Vec::new();
    let mut block_depths = Vec::new();
    visit_prepared_fragment(&xhtml, None, &mut |depth, event| {
        let part = match event {
            FragmentEvent::Start(tag) if tag.local_name.eq_ignore_ascii_case("br") => {
                Some(KanbanSvgFragmentPart::Break)
            }
            FragmentEvent::Start(tag)
                if [
                    "p",
                    "div",
                    "li",
                    "blockquote",
                    "pre",
                    "h1",
                    "h2",
                    "h3",
                    "h4",
                    "h5",
                    "h6",
                ]
                .iter()
                .any(|name| tag.local_name.eq_ignore_ascii_case(name)) =>
            {
                if !tag.empty {
                    block_depths.try_reserve(1)?;
                    block_depths.push(depth);
                }
                Some(KanbanSvgFragmentPart::BlockBoundary)
            }
            FragmentEvent::End(_) if block_depths.last() == Some(&depth) => {
                block_depths.pop();
                Some(KanbanSvgFragmentPart::BlockBoundary)
            }
            FragmentEvent::Text(range) => Some(KanbanSvgFragmentPart::Text(range)),
            _ => None,
        };
        if let Some(part) = part {
            parts.try_reserve(1)?;
            parts.push(part);
        }
        Ok(())
    })?;

    let mut line = String::new();
    let mut lines = Vec::new();
    let mut block_boundary = false;
    let mut blank_before_text = false;
    for part in parts {
        match part {
            KanbanSvgFragmentPart::Break => {
                lines.push(std::mem::take(&mut line));
                blank_before_text |= block_boundary;
                block_boundary = false;
            }
            KanbanSvgFragmentPart::BlockBoundary => {
                if trim_html_collapsible_ascii_whitespace(&line).is_empty() {
                    line.clear();
                } else {
                    block_boundary = true;
                }
            }
            KanbanSvgFragmentPart::Text(range) => {
                let text = mermaid_xhtml_label_text_content(&xhtml[range]).ok_or_else(|| {
                    Error::InvalidModel {
                        message: "Kanban native label XHTML is not text-projectable".to_owned(),
                    }
                })?;
                // Adjacent blocks share a boundary. Only an explicit break can add an empty row.
                if block_boundary || blank_before_text {
                    if trim_html_collapsible_ascii_whitespace(&text).is_empty() {
                        continue;
                    }
                    if block_boundary {
                        lines.push(std::mem::take(&mut line));
                        block_boundary = false;
                    }
                    if blank_before_text {
                        lines.push(String::new());
                        blank_before_text = false;
                    }
                }
                line.push_str(&text);
            }
        }
    }
    lines.push(line);
    Ok(lines)
}

struct KanbanSvgTextMeasurer<'a> {
    inner: &'a dyn TextMeasurer,
    style: &'a TextStyle,
}

impl TextMeasurer for KanbanSvgTextMeasurer<'_> {
    fn cancellation_requested(&self) -> bool {
        self.inner.cancellation_requested()
    }

    fn measure(&self, text: &str, _: &TextStyle) -> TextMetrics {
        // Every native row uses the enclosing SVG text style, including its weight.
        TextMetrics {
            width: self
                .inner
                .measure_svg_preserved_tspan_text_bbox_width_px(text, self.style),
            height: self.style.font_size.max(0.0) * 1.5,
            line_count: 1,
        }
    }
}

fn prepare_kanban_native_svg_label(
    xhtml: &str,
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
    max_width: f64,
) -> Result<(KanbanPreparedLabelGeometry, Vec<String>)> {
    let source_lines = kanban_xhtml_text_lines(xhtml)?;
    let svg_measurer = KanbanSvgTextMeasurer {
        inner: measurer,
        style,
    };
    let mut lines = Vec::new();
    let mut wrapped = false;
    let mut natural_width = 0.0_f64;
    let width = |line: &str| measurer.measure_svg_preserved_tspan_text_bbox_width_px(line, style);
    for line in source_lines {
        let line = trim_html_collapsible_ascii_whitespace(&line);
        let line_width = width(line);
        if !(max_width.is_finite() && max_width > 0.0 && line_width > max_width) {
            natural_width = natural_width.max(line_width);
            lines.push(line.to_owned());
            continue;
        }
        wrapped = true;
        // XHTML already established the hard breaks. The width pass consumes decoded words.
        let words = line
            .split(is_html_collapsible_ascii_whitespace)
            .filter(|part| !part.is_empty())
            .map(|word| (word.to_owned(), MermaidMarkdownWordType::Normal))
            .collect::<Vec<_>>();
        for row in wrap_markdown_word_lines(
            &svg_measurer,
            &[words],
            style,
            Some(max_width),
            WrapMode::SvgLikeSingleRun,
            true,
            SvgTextEntityMode::DecodedModel,
        ) {
            let row = row
                .iter()
                .map(|(word, _)| word.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let row = trim_html_collapsible_ascii_whitespace(&row);
            if !row.is_empty() {
                natural_width = natural_width.max(width(row));
                lines.push(row.to_owned());
            }
        }
    }
    let line_height = style.font_size.max(0.0) * 1.5;
    let geometry = KanbanPreparedLabelGeometry {
        content_height: if lines.iter().all(String::is_empty) {
            0.0
        } else {
            lines.len() as f64 * line_height
        },
        foreign_object_width: if wrapped {
            max_width.max(natural_width)
        } else {
            natural_width
        },
        wrapped,
    };
    Ok((geometry, lines))
}

fn prepare_kanban_markdown_label(
    markdown: &KanbanMarkdown<'_>,
    measurer: &dyn TextMeasurer,
    raw: &str,
    style: &TextStyle,
    max_width: f64,
    native_svg: bool,
) -> Result<KanbanPreparedLabel> {
    prepare_kanban_label(
        markdown,
        measurer,
        markdown.render(raw),
        style,
        max_width,
        native_svg,
    )
}

fn prepare_kanban_label(
    markdown: &KanbanMarkdown<'_>,
    measurer: &dyn TextMeasurer,
    html: String,
    style: &TextStyle,
    max_width: f64,
    native_svg: bool,
) -> Result<KanbanPreparedLabel> {
    if html.is_empty() {
        return Ok(KanbanPreparedLabel {
            geometry: KanbanPreparedLabelGeometry::empty(),
            #[cfg(feature = "native-compact")]
            compact_plain: true,
            content: if native_svg {
                KanbanLabelContent::Svg(Vec::new())
            } else {
                KanbanLabelContent::Html(html)
            },
        });
    }
    if native_svg {
        let (geometry, svg_lines) =
            prepare_kanban_native_svg_label(&html, measurer, style, max_width)?;
        return Ok(KanbanPreparedLabel {
            geometry,
            #[cfg(feature = "native-compact")]
            compact_plain: compact::plain_fragment(&html),
            content: KanbanLabelContent::Svg(svg_lines),
        });
    }
    let raw_metrics = markdown.measure_html(measurer, &html, style, None);
    let wrapped = max_width > 0.0 && raw_metrics.width > max_width;
    let metrics = if wrapped {
        markdown.measure_html(measurer, &html, style, Some(max_width))
    } else {
        raw_metrics
    };

    Ok(KanbanPreparedLabel {
        geometry: KanbanPreparedLabelGeometry {
            content_height: metrics.height,
            foreign_object_width: if wrapped {
                // CSS tables retain min-content expansion beyond their wrap constraint.
                metrics.width.max(max_width).max(0.0)
            } else {
                metrics.width.max(0.0)
            },
            wrapped,
        },
        #[cfg(feature = "native-compact")]
        compact_plain: true,
        content: KanbanLabelContent::Html(html),
    })
}

fn prepare_kanban_title_label(
    markdown: &KanbanMarkdown<'_>,
    measurer: &dyn TextMeasurer,
    raw: &str,
    style: &TextStyle,
    max_width: f64,
    native_svg: bool,
) -> Result<KanbanPreparedLabel> {
    let mut prepared =
        prepare_kanban_markdown_label(markdown, measurer, raw, style, max_width, native_svg)?;
    if raw.is_empty() {
        prepared.geometry.foreign_object_width = 0.0;
        if let KanbanLabelContent::Svg(lines) = &mut prepared.content {
            *lines = Vec::new();
        }
    }
    Ok(prepared)
}

fn prepare_kanban_metadata_label(
    markdown: &KanbanMarkdown<'_>,
    measurer: &dyn TextMeasurer,
    text: Option<&str>,
    style: &TextStyle,
    max_width: f64,
    native_svg: bool,
) -> Result<KanbanPreparedLabel> {
    // Metadata takes the non-Markdown HTML path. Keep its original source on the public model;
    // only this private terminal owns HTML parsing, sanitization, and XHTML serialization.
    let html = text
        .filter(|text| !text.is_empty())
        .map_or_else(String::new, |text| {
            merman_markup::sanitize::sanitize_xhtml(
                &format!(
                    "<p>{}</p>",
                    text.replace("\\n", "<br/>").replace('\n', "<br/>")
                ),
                markdown.sanitize_config.as_config(),
            )
        });
    prepare_kanban_label(markdown, measurer, html, style, max_width, native_svg)
}

fn kanban_layout_work_units(model: &KanbanDiagramRenderModel) -> usize {
    let sections = model.nodes.iter().filter(|node| node.is_group).count();
    let items = model
        .nodes
        .iter()
        .filter(|node| node.parent_id.is_some())
        .count();
    let non_empty_detail_labels = model
        .nodes
        .iter()
        .filter(|node| node.parent_id.is_some())
        .fold(0usize, |count, node| {
            count
                .saturating_add(usize::from(
                    node.ticket.as_deref().is_some_and(|text| !text.is_empty()),
                ))
                .saturating_add(usize::from(
                    node.assigned
                        .as_deref()
                        .is_some_and(|text| !text.is_empty()),
                ))
        });
    let detail_measurement_work =
        non_empty_detail_labels.saturating_mul(KANBAN_DETAIL_LABEL_MEASUREMENT_PASSES);

    model
        .nodes
        .len()
        .saturating_mul(2)
        .saturating_add(sections.saturating_mul(2))
        .saturating_add(items.saturating_mul(3))
        .saturating_add(detail_measurement_work)
}

#[cfg(test)]
pub(crate) fn layout_kanban_diagram_typed(
    model: &KanbanDiagramRenderModel,
    effective_config: &serde_json::Value,
    measurer: &dyn TextMeasurer,
) -> Result<KanbanDiagramLayout> {
    let effective_config = presentation_config_for_test(effective_config.clone());
    let work_meter = OperationWorkMeter::new(RenderResourcePolicy::interactive());
    prepare_kanban_diagram_typed_with_work_meter(
        model,
        &effective_config,
        None,
        measurer,
        &work_meter,
        None,
    )
    .map(|prepared| prepared.layout)
}

/// Prepares and admits a Kanban board against the operation's shared work and text budgets.
///
/// `fit_width` is the positive finite container width admitted by the host for FitWidth.
pub fn prepare_kanban_diagram(
    model: &KanbanDiagramRenderModel,
    effective_config: &PresentationConfig,
    native: Option<&FamilyTheme>,
    measurer: &dyn TextMeasurer,
    work_meter: &Arc<OperationWorkMeter>,
    fit_width: Option<f64>,
) -> Result<KanbanPreparedArtifact> {
    prepare_kanban_diagram_inner(
        model,
        effective_config,
        native,
        measurer,
        work_meter,
        Some(work_meter),
        fit_width,
    )?
    .with_retained_text_accounting(work_meter)
}

#[cfg(test)]
fn prepare_kanban_diagram_typed_with_work_meter(
    model: &KanbanDiagramRenderModel,
    effective_config: &PresentationConfig,
    native: Option<&FamilyTheme>,
    measurer: &dyn TextMeasurer,
    work_meter: &OperationWorkMeter,
    fit_width: Option<f64>,
) -> Result<KanbanPreparedArtifact> {
    prepare_kanban_diagram_inner(
        model,
        effective_config,
        native,
        measurer,
        work_meter,
        None,
        fit_width,
    )
}

fn prepare_kanban_diagram_inner(
    model: &KanbanDiagramRenderModel,
    effective_config: &PresentationConfig,
    native: Option<&FamilyTheme>,
    measurer: &dyn TextMeasurer,
    work_meter: &OperationWorkMeter,
    retained_text: Option<&Arc<OperationWorkMeter>>,
    fit_width: Option<f64>,
) -> Result<KanbanPreparedArtifact> {
    work_meter
        .policy()
        .check_model_complexity(merman_model::resources::model_complexity_from_kanban(model))?;
    work_meter.charge(kanban_layout_work_units(model))?;
    let native = native.map(KanbanNativeStyle::resolve);
    let common = native
        .is_none()
        .then(|| PreparedCommonCss::new(effective_config, None));
    let body = if let Some(native) = &native {
        native.body.clone()
    } else {
        config::common_label_style(common.as_ref().expect("Mermaid typography is prepared"))
    };
    let settings = KanbanPreparationSettings::resolve(effective_config, body);
    let ticket_template = settings.ticket.map(KanbanTicketTemplate::new);
    let section_width = settings.section_width;
    let viewbox_padding = settings.viewbox_padding;
    let padding = KANBAN_SECTION_PADDING_PX;
    let section_rect_y = -(section_width * 3.0) / 2.0;
    let title_inset = if native.is_some() {
        KANBAN_NATIVE_COLUMN_TITLE_INSET_PX
    } else {
        0.0
    };

    let legend_style = settings.text_style;
    let section_text_style = native
        .as_ref()
        .map_or(&legend_style, |style| &style.heading);
    let markdown = KanbanMarkdown::new(effective_config, settings.markdown_auto_wrap);

    let mut section_inputs = Vec::new();
    let mut node_index = 0;
    while node_index < model.nodes.len() {
        let section = &model.nodes[node_index];
        if !section.is_group {
            node_index += 1;
            continue;
        }
        let item_start = node_index + 1;
        let mut item_end = item_start;
        while item_end < model.nodes.len() && !model.nodes[item_end].is_group {
            let item = &model.nodes[item_end];
            // Full Kanban data is an occurrence sequence: each section is followed by its
            // cards, including repeated section IDs. Do not silently reparent malformed data
            // or regroup it by ID and duplicate already-expanded source occurrences.
            if let Some(parent) = item.parent_id.as_deref()
                && parent != section.id
            {
                return Err(Error::InvalidModel {
                    message: format!(
                        "Kanban card {} must follow its declared section {}",
                        item.id, section.id
                    ),
                });
            }
            item_end += 1;
        }
        section_inputs.push((section, item_start..item_end));
        node_index = item_end;
    }
    let item_capacity = section_inputs
        .iter()
        .map(|(_, items)| {
            model.nodes[items.start..items.end]
                .iter()
                .filter(|node| node.parent_id.is_some())
                .count()
        })
        .sum();
    let item_width = (section_width - 1.5 * padding).max(1.0);
    let item_inner_max_width = (item_width - padding).max(0.0);
    let mut max_label_height = KANBAN_SECTION_LABEL_HEIGHT_BASELINE_PX;
    let mut sections: Vec<KanbanSectionLayout> = Vec::with_capacity(section_inputs.len());
    let mut items: Vec<KanbanItemLayout> = Vec::with_capacity(item_capacity);
    let mut prepared_sections = Vec::with_capacity(section_inputs.len());
    let mut prepared_items = Vec::with_capacity(item_capacity);

    let section_radius = native
        .as_ref()
        .map_or(5.0, |style| style.form.container_radius);
    for (i, (section, _)) in section_inputs.iter().enumerate() {
        let index = (i + 1) as i64;
        let center_x = section_width * (index as f64) + ((index - 1) as f64 * padding) / 2.0;
        let center_y = 0.0;

        let prepared_label = prepare_kanban_markdown_label(
            &markdown,
            measurer,
            &section.label,
            section_text_style,
            section_width,
            native.is_some(),
        )?;
        let label_height = prepared_label
            .geometry
            .content_height
            .max(KANBAN_LABEL_FOREIGN_OBJECT_HEIGHT_PX)
            + title_inset;
        max_label_height = max_label_height.max(label_height);

        sections.push(KanbanSectionLayout {
            id: section.id.clone(),
            label: section.label.clone(),
            index,
            center_x,
            center_y,
            width: section_width,
            rect_y: section_rect_y,
            rect_height: (section_width * 3.0).max(1.0),
            rx: section_radius,
            ry: section_radius,
            label_width: prepared_label.geometry.foreign_object_width,
            label_height,
        });
        prepared_sections.push(prepared_label);
    }

    let mut section_item_ranges = fit_width.map(|_| Vec::with_capacity(sections.len()));
    let card_radius = native
        .as_ref()
        .map_or(MERMAID_TASK_RADIUS_PX, |style| style.form.radius);
    for (section, (_, item_range)) in sections.iter_mut().zip(&section_inputs) {
        let item_start = items.len();
        let top = section_rect_y + max_label_height;
        let mut y = top;

        for item in model.nodes[item_range.start..item_range.end]
            .iter()
            .filter(|node| node.parent_id.is_some())
        {
            let ticket_link = prepare_kanban_ticket_link(
                ticket_template.as_ref(),
                item.ticket.as_deref(),
                retained_text,
            )?;
            let width = item_width;

            // Mermaid's kanban items are rendered via `kanbanItem.ts`, which uses HTML labels for
            // the title and applies `max-width` clamping when the content needs wrapping. Mirror
            // that behavior so item heights match the upstream bbox-based layout.
            let prepared_title = prepare_kanban_title_label(
                &markdown,
                measurer,
                &item.label,
                &legend_style,
                item_inner_max_width,
                native.is_some(),
            )?;
            let detail_max_width = if native.is_some() {
                ((item_width - 3.0 * padding) / 2.0).max(1.0)
            } else {
                item_inner_max_width
            };
            let prepared_ticket = prepare_kanban_metadata_label(
                &markdown,
                measurer,
                item.ticket.as_deref(),
                &legend_style,
                detail_max_width,
                native.is_some(),
            )?;
            let prepared_assigned = prepare_kanban_metadata_label(
                &markdown,
                measurer,
                item.assigned.as_deref(),
                &legend_style,
                detail_max_width,
                native.is_some(),
            )?;

            let detail_height = prepared_ticket
                .geometry
                .content_height
                .max(prepared_assigned.geometry.content_height);
            let height = prepared_title.geometry.content_height
                + 2.0 * KANBAN_ITEM_LABEL_PADDING_Y_PX
                + if native.is_some() {
                    detail_height
                } else {
                    detail_height / 2.0
                };

            let center_x = section.center_x;
            let center_y = y + height / 2.0;

            items.push(KanbanItemLayout {
                id: item.id.clone(),
                label: item.label.clone(),
                parent_id: section.id.clone(),
                center_x,
                center_y,
                width,
                height: height.max(1.0),
                rx: card_radius,
                ry: card_radius,
                ticket: item.ticket.clone(),
                assigned: item.assigned.clone(),
                priority: item.priority.clone(),
                icon: item.icon.clone(),
            });
            prepared_items.push(KanbanPreparedItem {
                title: prepared_title,
                ticket: prepared_ticket,
                assigned: prepared_assigned,
                ticket_link,
                native_svg: native.is_some(),
            });

            y = center_y + height / 2.0 + padding / 2.0;
        }

        let height = (y - top + 3.0 * padding).max(50.0)
            + (max_label_height - KANBAN_SECTION_LABEL_HEIGHT_BASELINE_PX);
        section.rect_height = height.max(1.0);
        if let Some(ranges) = &mut section_item_ranges {
            ranges.push(item_start..items.len());
        }
    }

    if let Some((requested_width, ranges)) = fit_width.zip(section_item_ranges) {
        let gap = padding / 2.0;
        let inner_width = (requested_width - 2.0 * viewbox_padding).max(0.0);
        let capacity = (((inner_width + gap) / (section_width + gap)).floor() as usize)
            .max(1)
            .min(sections.len().max(1));
        let mut row_offset = 0.0;
        let mut row_height: f64 = 0.0;
        for (index, (section, item_range)) in sections.iter_mut().zip(ranges).enumerate() {
            work_meter.charge(1)?;
            let column = index % capacity;
            if column == 0 && index > 0 {
                row_offset += row_height + padding;
                row_height = 0.0;
            }
            row_height = row_height.max(section.rect_height);
            if index >= capacity {
                let x = section_width * (column + 1) as f64 + column as f64 * gap;
                let dx = x - section.center_x;
                section.center_x = x;
                section.center_y += row_offset;
                section.rect_y += row_offset;
                for item in &mut items[item_range] {
                    work_meter.charge(1)?;
                    item.center_x += dx;
                    item.center_y += row_offset;
                }
            }
        }
    }

    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;

    for s in &sections {
        let width = s.width.max(s.label_width);
        let left = s.center_x - width / 2.0;
        let right = left + width;
        let top = s.rect_y;
        let bottom = s.rect_y + s.rect_height;
        min_x = min_x.min(left);
        min_y = min_y.min(top);
        max_x = max_x.max(right);
        max_y = max_y.max(bottom);
    }
    for (n, prepared) in items.iter().zip(&prepared_items) {
        let left = n.center_x - n.width / 2.0;
        let right = n.center_x + n.width / 2.0;
        let top = n.center_y - n.height / 2.0;
        let bottom = n.center_y + n.height / 2.0;
        min_x = min_x.min(left);
        min_y = min_y.min(top);
        max_x = max_x.max(right);
        max_y = max_y.max(bottom);
        if let Some(native) = &native
            && !matches!(native.elevation, merman_theme_contract::v2::Elevation::Flat)
        {
            let depth = elevation::bounds(&native.elevation, task_body(n));
            min_x = min_x.min(depth.x0);
            min_y = min_y.min(depth.y0);
            max_x = max_x.max(depth.x1);
            max_y = max_y.max(depth.y1);
        }

        // Mermaid's final getBBox includes label foreignObjects that extend beyond fixed
        // card bodies. Preserve that canvas without changing the source-owned card width.
        let positions = prepared.label_positions(n);
        for (geometry, x, y) in [
            (prepared.title.geometry, positions.left_x, positions.title_y),
            (
                prepared.ticket.geometry,
                positions.left_x,
                positions.details_y,
            ),
            (
                prepared.assigned.geometry,
                positions.right_x,
                positions.details_y,
            ),
        ] {
            if geometry.foreign_object_width <= 0.0 {
                continue;
            }
            let x = n.center_x + x;
            let y = n.center_y + y;
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x + geometry.foreign_object_width);
            max_y = max_y.max(
                y + geometry
                    .content_height
                    .max(KANBAN_LABEL_FOREIGN_OBJECT_HEIGHT_PX),
            );
        }
    }

    let bounds = if min_x.is_finite() && min_y.is_finite() && max_x.is_finite() && max_y.is_finite()
    {
        Some(Bounds {
            min_x: min_x - viewbox_padding,
            min_y: min_y - viewbox_padding,
            max_x: max_x + viewbox_padding,
            max_y: max_y + viewbox_padding,
        })
    } else {
        None
    };

    let adaptation = if let Some(requested_width) = fit_width {
        let actual_width = match &bounds {
            Some(bounds) => bounds.max_x - bounds.min_x,
            None if sections.is_empty() => 100.0,
            None => f64::NAN,
        };
        if !actual_width.is_finite() {
            return Err(Error::InvalidModel {
                message: "fit-width Kanban bounds exceed finite layout coordinates".to_owned(),
            });
        }
        Some((requested_width, actual_width.max(1.0)))
    } else {
        None
    };
    let appearance = if let Some(style) = native {
        KanbanAppearance::Native(Box::new(style))
    } else {
        let css = KanbanCssBinding::mermaid(
            effective_config,
            common.expect("Mermaid typography is prepared"),
        )?;
        KanbanAppearance::Mermaid(css)
    };
    let layout = KanbanDiagramLayout {
        bounds,
        section_width,
        padding,
        max_label_height,
        viewbox_padding,
        use_max_width: settings.use_max_width,
        sections,
        items,
    };
    Ok(KanbanPreparedArtifact {
        layout,
        adaptation,
        sections: prepared_sections,
        items: prepared_items,
        appearance,
        _retained_text: None,
    })
}

#[cfg(test)]
pub(crate) fn prepare_kanban_artifact_from_layout_for_test(
    layout: &KanbanDiagramLayout,
    effective_config: &PresentationConfig,
    measurer: &dyn TextMeasurer,
) -> Result<KanbanPreparedArtifact> {
    let common = PreparedCommonCss::new(effective_config, None);
    let settings =
        KanbanPreparationSettings::resolve(effective_config, config::common_label_style(&common));
    let ticket_template = settings.ticket.map(KanbanTicketTemplate::new);
    let markdown = KanbanMarkdown::new(effective_config, settings.markdown_auto_wrap);
    let sections: Vec<KanbanPreparedLabel> = layout
        .sections
        .iter()
        .map(|section| {
            prepare_kanban_markdown_label(
                &markdown,
                measurer,
                &section.label,
                &settings.text_style,
                section.width,
                false,
            )
        })
        .collect::<Result<Vec<_>>>()?;
    let items: Vec<KanbanPreparedItem> = layout
        .items
        .iter()
        .map(|item| {
            Ok(KanbanPreparedItem {
                title: prepare_kanban_title_label(
                    &markdown,
                    measurer,
                    &item.label,
                    &settings.text_style,
                    (item.width - KANBAN_SECTION_PADDING_PX).max(0.0),
                    false,
                )?,
                ticket: prepare_kanban_metadata_label(
                    &markdown,
                    measurer,
                    item.ticket.as_deref(),
                    &settings.text_style,
                    (item.width - KANBAN_SECTION_PADDING_PX).max(0.0),
                    false,
                )?,
                assigned: prepare_kanban_metadata_label(
                    &markdown,
                    measurer,
                    item.assigned.as_deref(),
                    &settings.text_style,
                    (item.width - KANBAN_SECTION_PADDING_PX).max(0.0),
                    false,
                )?,
                ticket_link: prepare_kanban_ticket_link(
                    ticket_template.as_ref(),
                    item.ticket.as_deref(),
                    None,
                )?,
                native_svg: false,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let css = KanbanCssBinding::mermaid(effective_config, common)?;
    Ok(KanbanPreparedArtifact {
        layout: layout.clone(),
        adaptation: None,
        sections,
        items,
        appearance: KanbanAppearance::Mermaid(css),
        _retained_text: None,
    })
}

#[cfg(test)]
fn presentation_config_for_test(value: serde_json::Value) -> PresentationConfig {
    use merman_model::resources::{InputResourcePolicy, ResourceProfile};
    use merman_model::{MermaidConfig, OperationControl};

    PresentationConfig::from_config_controlled(
        MermaidConfig::from_value(value),
        &InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput),
        &OperationControl::new(),
    )
    .unwrap()
    .unwrap()
}

#[cfg(test)]
mod tests {
    use super::{
        FirstReplacement, kanban_layout_work_units, layout_kanban_diagram_typed,
        prepare_kanban_diagram, prepare_kanban_diagram_typed_with_work_meter,
        presentation_config_for_test,
    };

    fn replace_first_like_javascript(source: &str, search: &str, replacement: &str) -> String {
        let template = FirstReplacement::new(source, search);
        template
            .expand(replacement, template.lengths(replacement).0)
            .unwrap()
    }
    use merman_model::{
        families::kanban::{KanbanDiagramRenderModel, KanbanRenderNode},
        presentation::PresentationConfig,
    };
    use merman_render_core::Error;
    use merman_render_core::resources::{
        OperationWorkMeter, RenderResourcePolicy, ResourceLimitId,
    };
    use merman_render_core::text::{
        DeterministicTextMeasurer, TextMeasurer, TextMetrics, TextStyle,
    };
    use serde_json::json;
    use std::cell::Cell;

    fn section(id: &str, label: &str) -> KanbanRenderNode {
        let mut node = KanbanRenderNode::new(id, label);
        node.is_group = true;
        node
    }

    fn item(id: &str, label: &str, parent_id: &str) -> KanbanRenderNode {
        let mut node = KanbanRenderNode::new(id, label);
        node.parent_id = Some(parent_id.to_string());
        node
    }

    fn item_with_details(
        id: &str,
        label: &str,
        parent_id: &str,
        ticket: Option<&str>,
        assigned: Option<&str>,
    ) -> KanbanRenderNode {
        let mut node = item(id, label, parent_id);
        node.ticket = ticket.map(str::to_owned);
        node.assigned = assigned.map(str::to_owned);
        node
    }

    #[derive(Default)]
    struct CountingTextMeasurer {
        calls: Cell<usize>,
        inner: DeterministicTextMeasurer,
    }

    impl TextMeasurer for CountingTextMeasurer {
        fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
            self.calls.set(self.calls.get().saturating_add(1));
            self.inner.measure(text, style)
        }
    }

    #[test]
    fn kanban_geometry_constants_match_mermaid() {
        assert_eq!(super::KANBAN_SECTION_LABEL_HEIGHT_BASELINE_PX, 25.0);
        assert_eq!(super::KANBAN_SECTION_PADDING_PX, 10.0);
        assert_eq!(super::KANBAN_LABEL_FOREIGN_OBJECT_HEIGHT_PX, 24.0);
        assert_eq!(super::KANBAN_ITEM_LABEL_PADDING_Y_PX, 10.0);
    }

    #[test]
    fn kanban_native_labels_keep_multiple_xhtml_roots_and_explicit_breaks() {
        let lines = super::kanban_xhtml_text_lines(concat!(
            "<p>One <strong>&amp; two</strong><br/>three</p>",
            "<p>Four</p><p>Five <em>&lt; six</em></p>"
        ))
        .unwrap();
        assert_eq!(lines, ["One & two", "three", "Four", "Five < six"]);
        assert_eq!(
            super::kanban_xhtml_text_lines("<b>Bold</b> <i>italic</i>").unwrap(),
            ["Bold italic"]
        );
        assert_eq!(
            super::kanban_xhtml_text_lines("<p>A</p><br/>B").unwrap(),
            ["A", "", "B"]
        );
        assert_eq!(
            super::kanban_xhtml_text_lines("<p>A</p><br/>").unwrap(),
            ["A", ""]
        );
        assert_eq!(
            super::kanban_xhtml_text_lines("<p>A</p><br/><br/> ").unwrap(),
            ["A", "", ""]
        );
        assert_eq!(
            super::kanban_xhtml_text_lines(concat!(
                "<div><p>Alice</p>Bob<H6>Sprint 1</H6></div>\n",
                "<DIV>Tasks<br/><br/>Queued<br/></DIV>"
            ))
            .unwrap(),
            ["Alice", "Bob", "Sprint 1", "Tasks", "", "Queued", ""]
        );
    }

    #[test]
    fn kanban_native_lines_count_against_the_retained_text_limit() {
        use merman_theme_contract::v2::{BuiltinPreset, ThemeCompiler};
        use std::sync::Arc;

        let theme = ThemeCompiler::new()
            .compile_preset(BuiltinPreset::Studio, None)
            .unwrap();
        let details = (0..64).map(|_| "task").collect::<Vec<_>>().join("\\n");
        let model = KanbanDiagramRenderModel {
            nodes: vec![
                section("todo", "**Todo**"),
                item_with_details("task", "Some work", "todo", Some(&details), Some(&details)),
            ],
        };
        let policy = RenderResourcePolicy::unbounded_for_trusted_input();
        let prepare = |policy| {
            let meter = Arc::new(OperationWorkMeter::new(policy));
            let artifact = prepare_kanban_diagram(
                &model,
                &PresentationConfig::default(),
                Some(theme.family("kanban")),
                &DeterministicTextMeasurer::default(),
                &meter,
                None,
            );
            (artifact, meter)
        };
        let (artifact, meter) = prepare(policy);
        let artifact = artifact.unwrap();
        let item = &artifact.items[0];
        assert_eq!(item.ticket.svg_lines().len(), 64);
        assert_eq!(item.assigned.svg_lines().len(), 64);
        assert!(item.ticket.html().is_empty());
        let independent_minimum = [
            &artifact.sections[0],
            &item.title,
            &item.ticket,
            &item.assigned,
        ]
        .into_iter()
        .flat_map(|label| label.svg_lines())
        .map(|line| std::mem::size_of::<String>() + line.len())
        .sum::<usize>();
        let retained = meter.prepared_text_retained_bytes();
        assert!(retained > independent_minimum);
        drop(artifact);
        assert_eq!(meter.prepared_text_retained_bytes(), 0);

        let exact_policy = policy
            .with_limit(ResourceLimitId::MaxPreparedTextRetainedBytes, retained)
            .unwrap();
        assert!(prepare(exact_policy).0.is_ok());
        let tight_policy = policy
            .with_limit(ResourceLimitId::MaxPreparedTextRetainedBytes, retained - 1)
            .unwrap();
        let (artifact, meter) = prepare(tight_policy);
        let Error::ResourceLimitExceeded(limit) = artifact.unwrap_err() else {
            panic!("one byte below the retained line budget must reject the board");
        };
        assert_eq!(limit.actual, retained);
        assert_eq!(meter.prepared_text_retained_bytes(), 0);
    }

    #[test]
    fn kanban_prepared_text_owner_is_charged_and_released_without_html_payloads() {
        use std::sync::Arc;

        let prepare = |meter: &Arc<OperationWorkMeter>| {
            prepare_kanban_diagram(
                &KanbanDiagramRenderModel { nodes: Vec::new() },
                &PresentationConfig::default(),
                None,
                &DeterministicTextMeasurer::default(),
                meter,
                None,
            )
        };
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        let artifact = prepare(&meter).unwrap();
        assert!(meter.prepared_text_retained_bytes() > 0);
        drop(artifact);
        assert_eq!(meter.prepared_text_retained_bytes(), 0);

        let limited = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxPreparedTextRetainedBytes, 1)
                .unwrap(),
        ));
        let error = prepare(&limited).unwrap_err();
        let Error::ResourceLimitExceeded(error) = error else {
            panic!("expected prepared-text owner rejection");
        };
        assert_eq!(
            error.limit,
            ResourceLimitId::MaxPreparedTextRetainedBytes.as_str()
        );
        assert_eq!(limited.prepared_text_retained_bytes(), 0);
    }

    #[test]
    fn kanban_ticket_hrefs_count_every_retained_url_and_release_on_rejection() {
        use std::sync::Arc;

        let model = KanbanDiagramRenderModel {
            nodes: vec![
                section("todo", "Todo"),
                item_with_details("first", "Task", "todo", Some("MC-1"), None),
                item_with_details("second", "Task", "todo", Some("MC-2"), None),
                item_with_details("third", "Task", "todo", Some("MC-3"), None),
            ],
        };
        let short_url = "https://example.invalid/#TICKET#?owner=a&team=b";
        let long_url = format!(
            "https://example.invalid/{}/#TICKET#?owner=a&team=b",
            "a".repeat(8192)
        );
        for security_level in ["strict", "loose"] {
            let prepare = |ticket_base_url: &str, policy| {
                let config = presentation_config_for_test(json!({
                    "securityLevel": security_level,
                    "kanban": { "ticketBaseUrl": ticket_base_url }
                }));
                let meter = Arc::new(OperationWorkMeter::new(policy));
                let artifact = prepare_kanban_diagram(
                    &model,
                    &config,
                    None,
                    &DeterministicTextMeasurer::default(),
                    &meter,
                    None,
                );
                (artifact, meter)
            };
            let policy = RenderResourcePolicy::unbounded_for_trusted_input();
            let (short, short_meter) = prepare(short_url, policy);
            let short = short.unwrap();
            let short_bytes = short_meter.prepared_text_retained_bytes();
            let (long, long_meter) = prepare(&long_url, policy);
            let long = long.unwrap();
            let long_bytes = long_meter.prepared_text_retained_bytes();
            assert_eq!(long.items.len(), 3);
            assert_eq!(
                long_bytes - short_bytes,
                long.items.len() * (long_url.len() - short_url.len()),
                "each card retains its own serialized href: {security_level}"
            );
            for (index, item) in long.items.iter().enumerate() {
                let href = item.ticket_link.as_ref().unwrap().href.as_ref().unwrap();
                assert_eq!(
                    href.as_serialized_str(),
                    long_url
                        .replacen("#TICKET#", &format!("MC-{}", index + 1), 1)
                        .replace('&', "&amp;"),
                    "prepared href remains serialized exactly once: {security_level}"
                );
            }
            drop(short);
            drop(long);
            assert_eq!(short_meter.prepared_text_retained_bytes(), 0);
            assert_eq!(long_meter.prepared_text_retained_bytes(), 0);

            let (exact, exact_meter) = prepare(
                &long_url,
                policy
                    .with_limit(ResourceLimitId::MaxPreparedTextRetainedBytes, long_bytes)
                    .unwrap(),
            );
            let exact = exact.expect("the exact retained URL budget must admit all cards");
            assert_eq!(exact_meter.prepared_text_retained_bytes(), long_bytes);
            drop(exact);
            assert_eq!(exact_meter.prepared_text_retained_bytes(), 0);

            let (rejected, rejected_meter) = prepare(
                &long_url,
                policy
                    .with_limit(ResourceLimitId::MaxPreparedTextRetainedBytes, short_bytes)
                    .unwrap(),
            );
            let Error::ResourceLimitExceeded(error) = rejected.unwrap_err() else {
                panic!("long prepared hrefs must exceed the short URL budget");
            };
            assert_eq!(error.limit, "max_prepared_text_retained_bytes");
            assert_eq!(
                error.actual,
                long_url.len() - "#TICKET#".len() + "MC-1".len() + 4
            );
            assert_eq!(rejected_meter.prepared_text_retained_bytes(), 0);
            assert_eq!(rejected_meter.prepared_text_retained_bytes_peak(), 0);
        }
    }

    #[test]
    fn kanban_rejects_during_link_expansion_and_releases_previous_card_reservations() {
        use std::sync::Arc;

        let ticket = "$`$'$$$&#3";
        let prefix = format!("https://example.invalid/{}/", "a".repeat(4096));
        let suffix = "/#TICKET#?a&b";
        let config = presentation_config_for_test(json!({
            "securityLevel": "strict",
            "kanban": { "ticketBaseUrl": format!("{prefix}#TICKET#{suffix}") }
        }));
        let href_bytes = format!("{prefix}{prefix}{suffix}$#TICKET##3{suffix}")
            .replace('&', "&amp;")
            .len();
        let model = KanbanDiagramRenderModel {
            nodes: std::iter::once(section("todo", "Todo"))
                .chain((0..64).map(|index| {
                    item_with_details(&format!("task-{index}"), "Task", "todo", Some(ticket), None)
                }))
                .collect(),
        };
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(
                    ResourceLimitId::MaxPreparedTextRetainedBytes,
                    2 * href_bytes - 1,
                )
                .unwrap(),
        ));
        let Error::ResourceLimitExceeded(error) = prepare_kanban_diagram(
            &model,
            &config,
            None,
            &DeterministicTextMeasurer::default(),
            &meter,
            None,
        )
        .unwrap_err() else {
            panic!("expected rejection before allocating the second expanded link");
        };
        assert_eq!(error.limit, "max_prepared_text_retained_bytes");
        assert_eq!(error.actual, 2 * href_bytes);
        assert_eq!(meter.prepared_text_retained_bytes_peak(), href_bytes);
        assert_eq!(meter.prepared_text_retained_bytes(), 0);
    }

    #[test]
    fn kanban_rejected_ticket_urls_still_use_cumulative_layout_work() {
        use std::sync::Arc;

        let ticket = "TASK-1";
        let prefix = format!("javascript:{}", "a".repeat(4096));
        let base_url = format!("{prefix}#TICKET#");
        let expanded_bytes = prefix.len() + ticket.len();
        let config = presentation_config_for_test(json!({
            "securityLevel": "strict",
            "kanban": { "ticketBaseUrl": base_url }
        }));
        let model = KanbanDiagramRenderModel {
            nodes: vec![
                section("todo", "Todo"),
                item_with_details("task-1", "Task", "todo", Some(ticket), None),
                item_with_details("task-2", "Task", "todo", Some(ticket), None),
            ],
        };
        let base_work = kanban_layout_work_units(&model);
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::interactive()
                .with_limit(
                    ResourceLimitId::MaxLayoutWorkUnits,
                    base_work + expanded_bytes,
                )
                .unwrap()
                .with_limit(
                    ResourceLimitId::MaxPreparedTextRetainedBytes,
                    expanded_bytes,
                )
                .unwrap(),
        ));
        let Error::ResourceLimitExceeded(error) = prepare_kanban_diagram(
            &model,
            &config,
            None,
            &DeterministicTextMeasurer::default(),
            &meter,
            None,
        )
        .unwrap_err() else {
            panic!("expected the second link expansion to exceed the cumulative work budget");
        };
        assert_eq!(error.limit, "max_layout_work_units");
        assert_eq!(error.actual, base_work + 2 * expanded_bytes);
        assert_eq!(meter.used(), base_work + expanded_bytes);
        assert_eq!(meter.prepared_text_retained_bytes_peak(), expanded_bytes);
        assert_eq!(meter.prepared_text_retained_bytes(), 0);
    }

    #[test]
    fn kanban_retained_admission_observes_cancellation_before_the_budget() {
        use std::sync::Arc;

        let control = merman_model::OperationControl::new();
        let meter = Arc::new(OperationWorkMeter::new_with_control(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxPreparedTextRetainedBytes, 1)
                .unwrap(),
            control.clone(),
        ));
        let existing = meter.reserve_prepared_text_retained_bytes(1).unwrap();
        let model = KanbanDiagramRenderModel {
            nodes: vec![
                section("todo", "Todo"),
                item_with_details("task", "Task", "todo", Some("MC-1"), None),
            ],
        };
        let config = presentation_config_for_test(json!({
            "kanban": { "ticketBaseUrl": "https://example.invalid/#TICKET#" }
        }));
        let artifact = prepare_kanban_diagram_typed_with_work_meter(
            &model,
            &config,
            None,
            &DeterministicTextMeasurer::default(),
            &meter,
            None,
        )
        .unwrap();
        control.cancel();
        let Error::Cancelled(error) = artifact.with_retained_text_accounting(&meter).unwrap_err()
        else {
            panic!("cancellation must win over the insufficient retained budget");
        };
        assert_eq!(error.phase, merman_model::OperationPhase::Layout);
        assert_eq!(error.reason, merman_model::CancelReason::Requested);
        assert_eq!(meter.prepared_text_retained_bytes(), 1);
        assert_eq!(meter.prepared_text_retained_bytes_peak(), 1);
        drop(existing);
        assert_eq!(meter.prepared_text_retained_bytes(), 0);
    }

    #[test]
    fn kanban_preparation_measures_ticket_and_assignee_details() {
        let model = KanbanDiagramRenderModel {
            nodes: vec![
                section("todo", "**Todo**"),
                item_with_details("task", "Task", "todo", Some("MC-2038"), Some("Alice")),
            ],
        };
        let measurer = CountingTextMeasurer::default();
        let prepared = prepare_kanban_diagram_typed_with_work_meter(
            &model,
            &PresentationConfig::default(),
            None,
            &measurer,
            &OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input()),
            None,
        )
        .unwrap();
        assert!(measurer.calls.get() >= 4);
        assert!(prepared.items[0].ticket.geometry.content_height > 0.0);
        assert!(prepared.items[0].assigned.geometry.content_height > 0.0);
    }

    #[test]
    fn unthemed_preparation_preserves_visible_item_order_and_configured_typography() {
        let model = KanbanDiagramRenderModel {
            nodes: vec![
                item("orphan", "Before any section", "todo"),
                section("todo", "Todo"),
                KanbanRenderNode::new("detached", "No parent"),
                item("first", "First task", "todo"),
                section("done", "Done"),
                item("second", "Second task", "done"),
            ],
        };
        let config = presentation_config_for_test(json!({
            "fontFamily": "RootFallback",
            "themeVariables": {
                "fontFamily": "Configured, monospace",
                "fontSize": "22px"
            }
        }));
        let prepared = prepare_kanban_diagram_typed_with_work_meter(
            &model,
            &config,
            None,
            &CountingTextMeasurer::default(),
            &OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input()),
            None,
        )
        .unwrap();

        let ids: Vec<_> = prepared
            .layout
            .items
            .iter()
            .map(|item| item.id.as_str())
            .collect();
        assert_eq!(ids, ["first", "second"]);
        assert_eq!(prepared.items.len(), 2);
        assert!(
            prepared
                .layout
                .items
                .iter()
                .all(|item| item.rx == 5.0 && item.ry == 5.0)
        );
        let super::KanbanAppearance::Mermaid(css) = prepared.appearance() else {
            panic!("expected Mermaid appearance");
        };
        assert_eq!(css.common.font_family(), "Configured,monospace");
        assert_eq!(css.common.font_size_css(), "22px");
    }

    #[test]
    fn kanban_layout_work_units_charge_each_non_empty_detail_label() {
        let cases = [
            ("no details", None, None, 9),
            ("ticket only", Some("MC-2038"), None, 11),
            ("assigned only", None, Some("Alice"), 11),
            ("ticket and assigned", Some("MC-2038"), Some("Alice"), 13),
            ("empty details", Some(""), Some(""), 9),
        ];

        for (name, ticket, assigned, expected) in cases {
            let model = KanbanDiagramRenderModel {
                nodes: vec![
                    section("todo", "Todo"),
                    item_with_details("task-1", "Task", "todo", ticket, assigned),
                ],
            };

            assert_eq!(kanban_layout_work_units(&model), expected, "{name}");
        }
    }

    #[test]
    fn kanban_layout_work_budget_is_charged_before_detail_measurement() {
        let model = KanbanDiagramRenderModel {
            nodes: vec![
                section("todo", "Todo"),
                item_with_details("task-1", "Task", "todo", Some("MC-2038"), Some("Alice")),
            ],
        };
        let expected_work = kanban_layout_work_units(&model);
        let measurer = CountingTextMeasurer::default();
        let narrow_policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, expected_work - 1)
            .unwrap();
        let narrow_meter = OperationWorkMeter::new(narrow_policy);
        let error = prepare_kanban_diagram_typed_with_work_meter(
            &model,
            &presentation_config_for_test(json!({})),
            None,
            &measurer,
            &narrow_meter,
            None,
        )
        .unwrap_err();

        let Error::ResourceLimitExceeded(error) = error else {
            panic!("expected structured layout work rejection");
        };
        assert_eq!(error.actual, expected_work);
        assert_eq!(error.max, expected_work - 1);
        assert_eq!(narrow_meter.used(), 0);
        assert_eq!(measurer.calls.get(), 0);

        let exact_policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, expected_work)
            .unwrap();
        let exact_meter = OperationWorkMeter::new(exact_policy);
        let exact_measurer = CountingTextMeasurer::default();
        prepare_kanban_diagram_typed_with_work_meter(
            &model,
            &presentation_config_for_test(json!({})),
            None,
            &exact_measurer,
            &exact_meter,
            None,
        )
        .unwrap();

        assert_eq!(exact_meter.used(), expected_work);
        assert!(exact_measurer.calls.get() > 0);
    }

    #[test]
    fn kanban_ticket_placeholder_replacement_matches_javascript_string_replace() {
        assert_eq!(
            replace_first_like_javascript("pre#TICKET#post#TICKET#", "#TICKET#", "MC-2038"),
            "preMC-2038post#TICKET#"
        );
        assert_eq!(
            replace_first_like_javascript("left#TICKET#right", "#TICKET#", "$$"),
            "left$right"
        );
        assert_eq!(
            replace_first_like_javascript("left#TICKET#right", "#TICKET#", "$&"),
            "left#TICKET#right"
        );
        assert_eq!(
            replace_first_like_javascript("left#TICKET#right", "#TICKET#", "$`"),
            "leftleftright"
        );
        assert_eq!(
            replace_first_like_javascript("left#TICKET#right", "#TICKET#", "$'"),
            "leftrightright"
        );
        assert_eq!(
            replace_first_like_javascript("https://example.test/tickets", "#TICKET#", "$&"),
            "https://example.test/tickets"
        );
    }

    #[test]
    fn kanban_layout_uses_mermaid_padding() {
        let model = KanbanDiagramRenderModel {
            nodes: vec![
                section("todo", "Todo"),
                item("task-1", "Task", "todo"),
                section("doing", "Doing"),
            ],
        };
        let measurer = DeterministicTextMeasurer {
            char_width_factor: 8.0,
            line_height_factor: 16.0,
        };

        let layout = layout_kanban_diagram_typed(&model, &json!({}), &measurer).unwrap();

        assert_eq!(layout.padding, super::KANBAN_SECTION_PADDING_PX);
        assert!(layout.use_max_width);
        assert_eq!(
            layout.items[0].width,
            layout.section_width - 1.5 * super::KANBAN_SECTION_PADDING_PX
        );
    }

    #[test]
    fn kanban_layout_measures_rendered_markdown_instead_of_source_markers() {
        let markdown_model = KanbanDiagramRenderModel {
            nodes: vec![
                section("todo", "Todo"),
                item("task-1", "*aaaa aaaa aaaaaaa*", "todo"),
                item("task-2", "Next", "todo"),
            ],
        };
        let plain_model = KanbanDiagramRenderModel {
            nodes: vec![
                section("todo", "Todo"),
                item("task-1", "aaaa aaaa aaaaaaa", "todo"),
                item("task-2", "Next", "todo"),
            ],
        };
        let measurer = DeterministicTextMeasurer::default();

        let markdown_layout =
            layout_kanban_diagram_typed(&markdown_model, &json!({}), &measurer).unwrap();
        let plain_layout =
            layout_kanban_diagram_typed(&plain_model, &json!({}), &measurer).unwrap();

        assert_eq!(
            markdown_layout.items[0].height,
            plain_layout.items[0].height
        );
        assert_eq!(
            markdown_layout.items[1].center_y,
            plain_layout.items[1].center_y
        );
        assert_eq!(
            markdown_layout.sections[0].rect_height,
            plain_layout.sections[0].rect_height
        );
        let markdown_bounds = markdown_layout.bounds.as_ref().unwrap();
        let plain_bounds = plain_layout.bounds.as_ref().unwrap();
        assert_eq!(markdown_bounds.min_x, plain_bounds.min_x);
        assert_eq!(markdown_bounds.min_y, plain_bounds.min_y);
        assert_eq!(markdown_bounds.max_x, plain_bounds.max_x);
        assert_eq!(markdown_bounds.max_y, plain_bounds.max_y);
    }

    #[test]
    fn kanban_layout_uses_mermaid_mindmap_viewport_config_precedence() {
        let model = KanbanDiagramRenderModel {
            nodes: vec![section("todo", "Todo")],
        };
        let measurer = DeterministicTextMeasurer {
            char_width_factor: 8.0,
            line_height_factor: 16.0,
        };

        let layout = layout_kanban_diagram_typed(
            &model,
            &json!({
                "mindmap": {
                    "padding": 3,
                    "useMaxWidth": false
                },
                "kanban": {
                    "padding": 12,
                    "useMaxWidth": true
                }
            }),
            &measurer,
        )
        .unwrap();

        assert_eq!(layout.viewbox_padding, 3.0);
        assert!(!layout.use_max_width);
    }
}
