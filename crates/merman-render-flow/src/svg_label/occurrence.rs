//! Retained label occurrences consumed by Flow geometry and SVG terminals.

#[cfg(any(test, feature = "test-support"))]
use std::sync::Mutex;
use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    sync::{Arc, OnceLock},
};

use merman_markup::sanitize::{PlainLabel as PlainLabelRef, certify_plain_label};
use merman_model::family::DiagramFamilyId;
use merman_render_core::{
    html::{HtmlOutputError, HtmlSanitizeSink},
    math::{
        ConfiguredMathBackend, MathPreparationOutcome, MathPreparationUnavailable,
        PrepareMathLabelRequest, PreparedMathEvidenceLease, PreparedMathExpectation,
        PreparedMathLabel, PreparedMathOccurrenceId,
    },
    mermaid_style::HtmlTextGeometryDeclarations,
    resources::{
        OperationWorkError, OperationWorkMeter, PreparedTextRetainedReservation,
        RenderResourcePolicy, ResourceLimitExceeded,
    },
    text::{
        TextMeasurer, TextMetrics, TextStyle, WrapMode,
        create_text_html::{
            FlowchartLabelMetricsRequest, flowchart_label_html_source,
            flowchart_label_sanitize_config,
        },
        html_label_layout::measure_flowchart_html_label,
        literal_label::{FlowchartSvgLabelSource, FlowchartSvgWidthMode},
        measurement::{MeasurementReuseKey, TextMeasurementOperation, measurement_reuse_key},
    },
};
use rustc_hash::FxHashMap;

use super::{
    FLOWCHART_PREPARED_OWNER_SLOT_BYTES, FlowchartNodeSourceTypography,
    FlowchartSvgLabelMeasurementRequest, FlowchartSvgLabelSourceEntry,
    FlowchartSvgLabelWrapBindingRequest, FlowchartSvgMarkdownLine, FlowchartSvgTextStyleKey,
    FlowchartSvgWrapping, PreparedFlowchartSvgLabel, normalized_label_width_bits,
};
use crate::{
    layout_config::FlowchartBaseTypographyPlan, node_geometry::PreparedFlowchartNodeGeometry,
    style::FlowchartTerminalForeground,
};

pub const FLOWCHART_RENDER_ID_RECORD_BYTES: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FlowchartSvgLabelOwner {
    Node(usize),
    EmptySubgraphNode(usize),
    Edge(usize),
    SubgraphTitle(usize),
    SwimlaneNode(usize),
    SwimlaneEdgeLabel(usize),
    SwimlaneGroupTitle(usize),
}

impl FlowchartSvgLabelOwner {
    fn semantic_index(self) -> usize {
        match self {
            Self::Node(index)
            | Self::EmptySubgraphNode(index)
            | Self::Edge(index)
            | Self::SubgraphTitle(index)
            | Self::SwimlaneNode(index)
            | Self::SwimlaneEdgeLabel(index)
            | Self::SwimlaneGroupTitle(index) => index,
        }
    }

    pub fn prepared_math_occurrence_id(self) -> PreparedMathOccurrenceId {
        match self {
            Self::Node(index) => {
                PreparedMathOccurrenceId::indexed(DiagramFamilyId::FLOWCHART, "node-label", index)
            }
            Self::EmptySubgraphNode(index) => PreparedMathOccurrenceId::indexed(
                DiagramFamilyId::FLOWCHART,
                "empty-subgraph-node-label",
                index,
            ),
            Self::Edge(index) => {
                PreparedMathOccurrenceId::indexed(DiagramFamilyId::FLOWCHART, "edge-label", index)
            }
            Self::SubgraphTitle(index) => PreparedMathOccurrenceId::indexed(
                DiagramFamilyId::FLOWCHART,
                "subgraph-title",
                index,
            ),
            Self::SwimlaneNode(index) => {
                PreparedMathOccurrenceId::indexed(DiagramFamilyId::SWIMLANE, "node-label", index)
            }
            Self::SwimlaneEdgeLabel(index) => {
                PreparedMathOccurrenceId::indexed(DiagramFamilyId::SWIMLANE, "edge-label", index)
            }
            Self::SwimlaneGroupTitle(index) => {
                PreparedMathOccurrenceId::indexed(DiagramFamilyId::SWIMLANE, "group-title", index)
            }
        }
    }
}

#[derive(Debug)]
struct FlowchartSvgLabelRoleSlots<T> {
    entries: Vec<(usize, T)>,
}

impl<T> Default for FlowchartSvgLabelRoleSlots<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

impl<T> FlowchartSvgLabelRoleSlots<T> {
    fn get(&self, index: usize) -> Option<&T> {
        let (last_index, last_value) = self.entries.last()?;
        if index >= *last_index {
            return (index == *last_index).then_some(last_value);
        }
        if *last_index == self.entries.len() - 1 {
            // These entries are strictly ordered, so a full prefix has no holes.
            return Some(&self.entries[index].1);
        }
        self.entries
            .binary_search_by_key(&index, |(entry_index, _)| *entry_index)
            .ok()
            .map(|position| &self.entries[position].1)
    }

    fn insert(&mut self, index: usize, value: T) {
        if self
            .entries
            .last()
            .is_none_or(|(last_index, _)| *last_index < index)
        {
            self.entries.push((index, value));
            return;
        }

        match self
            .entries
            .binary_search_by_key(&index, |(entry_index, _)| *entry_index)
        {
            Ok(position) => self.entries[position].1 = value,
            Err(position) => self.entries.insert(position, (index, value)),
        }
    }

    fn remove(&mut self, index: usize) -> Option<T> {
        let (last_index, _) = self.entries.last()?;
        if index >= *last_index {
            return if index == *last_index {
                self.entries.pop().map(|(_, value)| value)
            } else {
                None
            };
        }
        self.entries
            .binary_search_by_key(&index, |(entry_index, _)| *entry_index)
            .ok()
            .map(|position| self.entries.remove(position).1)
    }

    #[cfg(any(test, feature = "test-support"))]
    fn len(&self) -> usize {
        self.entries.len()
    }

    fn is_dense_prefix(&self, count: usize) -> bool {
        self.entries.len() == count
            && (count == 0
                || self
                    .entries
                    .last()
                    .is_some_and(|(last_index, _)| *last_index == count - 1))
    }

    fn into_iter(self) -> impl Iterator<Item = (usize, T)> {
        self.entries.into_iter()
    }
}

/// Compact semantic-owner storage. Entries are sorted by semantic index within each role,
/// so sparse source indices do not allocate placeholders for labels that do not exist.
#[derive(Debug)]
pub struct FlowchartSvgLabelSlots<T> {
    nodes: FlowchartSvgLabelRoleSlots<T>,
    empty_subgraph_nodes: FlowchartSvgLabelRoleSlots<T>,
    edges: FlowchartSvgLabelRoleSlots<T>,
    subgraph_titles: FlowchartSvgLabelRoleSlots<T>,
    swimlane_nodes: FlowchartSvgLabelRoleSlots<T>,
    swimlane_edge_labels: FlowchartSvgLabelRoleSlots<T>,
    swimlane_group_titles: FlowchartSvgLabelRoleSlots<T>,
}

impl<T> Default for FlowchartSvgLabelSlots<T> {
    fn default() -> Self {
        Self {
            nodes: FlowchartSvgLabelRoleSlots::default(),
            empty_subgraph_nodes: FlowchartSvgLabelRoleSlots::default(),
            edges: FlowchartSvgLabelRoleSlots::default(),
            subgraph_titles: FlowchartSvgLabelRoleSlots::default(),
            swimlane_nodes: FlowchartSvgLabelRoleSlots::default(),
            swimlane_edge_labels: FlowchartSvgLabelRoleSlots::default(),
            swimlane_group_titles: FlowchartSvgLabelRoleSlots::default(),
        }
    }
}

impl<T> FlowchartSvgLabelSlots<T> {
    pub fn get(&self, owner: FlowchartSvgLabelOwner) -> Option<&T> {
        match owner {
            FlowchartSvgLabelOwner::Node(index) => self.nodes.get(index),
            FlowchartSvgLabelOwner::EmptySubgraphNode(index) => {
                self.empty_subgraph_nodes.get(index)
            }
            FlowchartSvgLabelOwner::Edge(index) => self.edges.get(index),
            FlowchartSvgLabelOwner::SubgraphTitle(index) => self.subgraph_titles.get(index),
            FlowchartSvgLabelOwner::SwimlaneNode(index) => self.swimlane_nodes.get(index),
            FlowchartSvgLabelOwner::SwimlaneEdgeLabel(index) => {
                self.swimlane_edge_labels.get(index)
            }
            FlowchartSvgLabelOwner::SwimlaneGroupTitle(index) => {
                self.swimlane_group_titles.get(index)
            }
        }
    }

    pub fn insert(&mut self, owner: FlowchartSvgLabelOwner, value: T) {
        match owner {
            FlowchartSvgLabelOwner::Node(index) => self.nodes.insert(index, value),
            FlowchartSvgLabelOwner::EmptySubgraphNode(index) => {
                self.empty_subgraph_nodes.insert(index, value)
            }
            FlowchartSvgLabelOwner::Edge(index) => self.edges.insert(index, value),
            FlowchartSvgLabelOwner::SubgraphTitle(index) => {
                self.subgraph_titles.insert(index, value)
            }
            FlowchartSvgLabelOwner::SwimlaneNode(index) => self.swimlane_nodes.insert(index, value),
            FlowchartSvgLabelOwner::SwimlaneEdgeLabel(index) => {
                self.swimlane_edge_labels.insert(index, value)
            }
            FlowchartSvgLabelOwner::SwimlaneGroupTitle(index) => {
                self.swimlane_group_titles.insert(index, value)
            }
        }
    }

    pub fn remove(&mut self, owner: FlowchartSvgLabelOwner) -> Option<T> {
        match owner {
            FlowchartSvgLabelOwner::Node(index) => self.nodes.remove(index),
            FlowchartSvgLabelOwner::EmptySubgraphNode(index) => {
                self.empty_subgraph_nodes.remove(index)
            }
            FlowchartSvgLabelOwner::Edge(index) => self.edges.remove(index),
            FlowchartSvgLabelOwner::SubgraphTitle(index) => self.subgraph_titles.remove(index),
            FlowchartSvgLabelOwner::SwimlaneNode(index) => self.swimlane_nodes.remove(index),
            FlowchartSvgLabelOwner::SwimlaneEdgeLabel(index) => {
                self.swimlane_edge_labels.remove(index)
            }
            FlowchartSvgLabelOwner::SwimlaneGroupTitle(index) => {
                self.swimlane_group_titles.remove(index)
            }
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn entry_count(&self) -> usize {
        [
            &self.nodes,
            &self.empty_subgraph_nodes,
            &self.edges,
            &self.subgraph_titles,
            &self.swimlane_nodes,
            &self.swimlane_edge_labels,
            &self.swimlane_group_titles,
        ]
        .into_iter()
        .map(|slots| slots.len())
        .sum()
    }

    fn for_each(self, mut visit: impl FnMut(FlowchartSvgLabelOwner, T)) {
        for (index, value) in self.nodes.into_iter() {
            visit(FlowchartSvgLabelOwner::Node(index), value);
        }
        for (index, value) in self.empty_subgraph_nodes.into_iter() {
            visit(FlowchartSvgLabelOwner::EmptySubgraphNode(index), value);
        }
        for (index, value) in self.edges.into_iter() {
            visit(FlowchartSvgLabelOwner::Edge(index), value);
        }
        for (index, value) in self.subgraph_titles.into_iter() {
            visit(FlowchartSvgLabelOwner::SubgraphTitle(index), value);
        }
        for (index, value) in self.swimlane_nodes.into_iter() {
            visit(FlowchartSvgLabelOwner::SwimlaneNode(index), value);
        }
        for (index, value) in self.swimlane_edge_labels.into_iter() {
            visit(FlowchartSvgLabelOwner::SwimlaneEdgeLabel(index), value);
        }
        for (index, value) in self.swimlane_group_titles.into_iter() {
            visit(FlowchartSvgLabelOwner::SwimlaneGroupTitle(index), value);
        }
    }

    fn iter(&self) -> impl Iterator<Item = &T> {
        [
            &self.nodes,
            &self.empty_subgraph_nodes,
            &self.edges,
            &self.subgraph_titles,
            &self.swimlane_nodes,
            &self.swimlane_edge_labels,
            &self.swimlane_group_titles,
        ]
        .into_iter()
        .flat_map(|slots| slots.entries.iter().map(|(_, value)| value))
    }
}

#[derive(Debug, Default)]
pub struct PendingFlowchartSvgLabels {
    pub node_source_typography: FlowchartSvgLabelSlots<Arc<FlowchartNodeSourceTypography>>,
    pub(super) shared_typography_reservations:
        FlowchartSvgLabelSlots<PreparedTextRetainedReservation>,
    pub node_geometry: FlowchartSvgLabelSlots<PreparedFlowchartNodeGeometry>,
    pub sources: FlowchartSvgLabelSlots<FlowchartSvgLabelSourceEntry>,
    pub prepared: FlowchartSvgLabelSlots<PreparedFlowchartSvgLabel>,
    pub math: FlowchartSvgLabelSlots<PreparedFlowchartMathLabel>,
    pub html: FlowchartSvgLabelSlots<PreparedFlowchartHtmlLabel>,
    pub render_ids: FlowchartSvgLabelSlots<Box<str>>,
    pub render_id_reservations: FlowchartSvgLabelSlots<PreparedTextRetainedReservation>,
    group_title_markdown: FlowchartSvgLabelRoleSlots<PreparedFlowchartGroupTitle>,
}

#[derive(Debug)]
struct PreparedFlowchartGroupTitle {
    lines: Vec<FlowchartSvgMarkdownLine>,
    _reservation: Option<PreparedTextRetainedReservation>,
}

#[cfg(feature = "layout-shoal-flat")]
impl PendingFlowchartSvgLabels {
    pub(super) fn insert_group_title_markdown(
        &mut self,
        ordinal: usize,
        lines: Vec<FlowchartSvgMarkdownLine>,
        work: Option<&Arc<OperationWorkMeter>>,
    ) -> merman_render_core::Result<()> {
        let mut bytes = FLOWCHART_PREPARED_OWNER_SLOT_BYTES
            .saturating_add(std::mem::size_of::<PreparedFlowchartGroupTitle>())
            .saturating_add(
                lines
                    .capacity()
                    .saturating_mul(std::mem::size_of::<FlowchartSvgMarkdownLine>()),
            );
        for line in &lines {
            bytes = bytes.saturating_add(
                line.capacity()
                    .saturating_mul(
                        std::mem::size_of::<(String, super::MermaidMarkdownWordType)>(),
                    ),
            );
            for (word, _) in line {
                bytes = bytes.saturating_add(word.capacity());
            }
        }
        let reservation = work
            .map(|work| work.reserve_prepared_text_retained_bytes(bytes))
            .transpose()?;
        self.group_title_markdown
            .entries
            .try_reserve(1)
            .map_err(|_| merman_render_core::Error::LayoutAllocationFailed {
                backend: "flowchart group title",
            })?;
        self.group_title_markdown.insert(
            ordinal,
            PreparedFlowchartGroupTitle {
                lines,
                _reservation: reservation,
            },
        );
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct CachedHtmlRawWidth {
    style: Arc<FlowchartSvgTextStyleKey>,
    wrapped_key: MeasurementReuseKey,
    raw_width: f64,
}

#[derive(Debug)]
pub struct PreparedFlowchartHtmlLabel {
    source: Box<str>,
    label_type: Box<str>,
    content: PreparedFlowchartHtmlContent,
    cached_raw_width: Option<CachedHtmlRawWidth>,
    _retained_reservation: Option<PreparedTextRetainedReservation>,
}

#[derive(Debug)]
enum PreparedFlowchartHtmlContent {
    Plain,
    Xhtml(String),
}

impl PreparedFlowchartHtmlLabel {
    pub fn prepare(
        request: &FlowchartLabelMetricsRequest<'_>,
        work_meter: Option<&Arc<OperationWorkMeter>>,
    ) -> Result<Self, OperationWorkError> {
        Self::prepare_with_code_font(request, work_meter, None)
    }

    pub(crate) fn prepare_with_code_font(
        request: &FlowchartLabelMetricsRequest<'_>,
        work_meter: Option<&Arc<OperationWorkMeter>>,
        code_font_family: Option<&str>,
    ) -> Result<Self, OperationWorkError> {
        let resolved_config = flowchart_label_sanitize_config(request.config);
        let owner_bytes = std::mem::size_of::<PreparedFlowchartHtmlLabel>()
            .saturating_add(FLOWCHART_PREPARED_OWNER_SLOT_BYTES)
            .saturating_add(request.raw_label.len())
            .saturating_add(request.label_type.len());
        let trusted_meter;
        let work = match work_meter.map(Arc::as_ref) {
            Some(work) => work,
            None => {
                trusted_meter =
                    OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
                &trusted_meter
            }
        };
        work.preflight_prepared_text_retained_bytes(owner_bytes)?;
        work.charge(1usize.saturating_add(request.raw_label.len() / 64))?;
        if request.wrap_mode == WrapMode::HtmlLike
            && code_font_family.is_none()
            && measurement_reuse_key(request.measurer, TextMeasurementOperation::Wrapped).is_some()
            && resolved_config
                .get("dompurifyConfig")
                .is_none_or(|value| !value.is_object())
            && let Some(PlainLabelRef::HtmlParagraph(text)) =
                certified_ascii_paragraph(request, &resolved_config)
        {
            work.checkpoint(merman_model::OperationPhase::Layout)?;
            let retained_bytes = owner_bytes
                .saturating_add(text.len())
                .saturating_add("<p></p>".len());
            work.preflight_prepared_text_retained_bytes(retained_bytes)?;
            let reservation = work_meter
                .map(|work| work.reserve_prepared_text_retained_bytes(retained_bytes))
                .transpose()?;
            return Ok(Self {
                source: text.into(),
                label_type: request.label_type.into(),
                content: PreparedFlowchartHtmlContent::Plain,
                cached_raw_width: None,
                _retained_reservation: reservation,
            });
        }
        let max = work
            .remaining_prepared_text_retained_bytes()
            .map_or(usize::MAX, |remaining| {
                remaining.saturating_sub(owner_bytes)
            });
        let parse_work = Cell::new(0);
        let sink =
            HtmlSanitizeSink::new(max, work, &parse_work, merman_model::OperationPhase::Layout);
        let html =
            flowchart_label_html_source(request.raw_label, request.label_type, request.config);
        let xhtml = match merman_markup::sanitize::sanitize_xhtml_with_sink(
            &html,
            resolved_config.as_ref(),
            &sink,
        ) {
            Ok(xhtml) => xhtml,
            Err(merman_markup::sanitize::SanitizeFailure::Output(HtmlOutputError::Operation(
                error,
            ))) => {
                return Err(error);
            }
            Err(merman_markup::sanitize::SanitizeFailure::Output(HtmlOutputError::Limit {
                attempted,
            })) => {
                work.preflight_prepared_text_retained_bytes(owner_bytes.saturating_add(attempted))?;
                String::new()
            }
            // Preserve the string sanitizer's fail-closed compatibility behavior.
            Err(_) => String::new(),
        };
        let xhtml = if let Some(family) = code_font_family {
            native_code_font(xhtml, family, owner_bytes, work)?
        } else {
            xhtml
        };
        let retained_bytes = owner_bytes.saturating_add(xhtml.len());
        let reservation = work_meter
            .map(|work| work.reserve_prepared_text_retained_bytes(retained_bytes))
            .transpose()?;
        Ok(Self {
            source: request.raw_label.into(),
            label_type: request.label_type.into(),
            content: PreparedFlowchartHtmlContent::Xhtml(xhtml),
            cached_raw_width: None,
            _retained_reservation: reservation,
        })
    }

    pub fn layout_metrics(
        &self,
        request: FlowchartLabelMetricsRequest<'_>,
        geometry: HtmlTextGeometryDeclarations,
    ) -> TextMetrics {
        self.measure_plain_or_xhtml(request, geometry).0
    }

    pub(super) fn layout_metrics_and_cache_raw_width(
        &mut self,
        request: FlowchartLabelMetricsRequest<'_>,
        geometry: HtmlTextGeometryDeclarations,
        recent_style: &mut Option<Arc<FlowchartSvgTextStyleKey>>,
    ) -> TextMetrics {
        let measurer = request.measurer;
        let style = request.style;
        let (metrics, raw_width) = self.measure_plain_or_xhtml(request, geometry);
        if let Some(raw_width) = raw_width
            && geometry.is_empty()
            && let Some(wrapped_key) =
                measurement_reuse_key(measurer, TextMeasurementOperation::Wrapped)
        {
            let style_key = match recent_style.as_ref().filter(|key| key.matches(style)) {
                Some(previous) => Arc::clone(previous),
                None => {
                    let key = Arc::new(FlowchartSvgTextStyleKey::new(style));
                    *recent_style = Some(Arc::clone(&key));
                    key
                }
            };
            self.cached_raw_width = Some(CachedHtmlRawWidth {
                style: style_key,
                wrapped_key,
                raw_width,
            });
        }
        metrics
    }

    fn measure_plain_or_xhtml(
        &self,
        request: FlowchartLabelMetricsRequest<'_>,
        geometry: HtmlTextGeometryDeclarations,
    ) -> (TextMetrics, Option<f64>) {
        if !matches!(self.content, PreparedFlowchartHtmlContent::Plain) || !geometry.is_empty() {
            return (
                measure_flowchart_html_label(request, &self.xhtml(), geometry, true),
                None,
            );
        }
        let text = if self.source.contains("  ") {
            let mut collapsed = String::with_capacity(self.source.len());
            for word in self.source.split(' ').filter(|word| !word.is_empty()) {
                if !collapsed.is_empty() {
                    collapsed.push(' ');
                }
                collapsed.push_str(word);
            }
            Cow::Owned(collapsed)
        } else {
            Cow::Borrowed(self.source.as_ref())
        };
        let mut metrics = request.measurer.measure_wrapped(
            &text,
            request.style,
            request.max_width_px,
            WrapMode::HtmlLike,
        );
        let raw_width = if request.label_type == "markdown" {
            let max = request
                .max_width_px
                .filter(|width| width.is_finite() && *width > 0.0);
            if let Some(max) = max {
                let unwrapped = request
                    .measurer
                    .measure_wrapped(&text, request.style, None, WrapMode::HtmlLike)
                    .width;
                let rounded = merman_render_core::text::round_to_1_64_px(unwrapped);
                if unwrapped > max {
                    metrics.width = metrics.width.max(max);
                } else {
                    metrics.width = merman_render_core::text::round_to_1_64_px(metrics.width);
                    metrics.width = metrics.width.min(max);
                }
                Some(rounded)
            } else {
                metrics.width = merman_render_core::text::round_to_1_64_px(metrics.width);
                Some(metrics.width)
            }
        } else if request.max_width_px.is_none() || metrics.line_count <= 1 {
            Some(metrics.width)
        } else {
            None
        };
        (metrics, raw_width)
    }

    pub fn plain_text(&self) -> Option<&str> {
        match &self.content {
            PreparedFlowchartHtmlContent::Plain => Some(&self.source),
            PreparedFlowchartHtmlContent::Xhtml(_) => None,
        }
    }

    pub fn cached_raw_width(
        &self,
        measurer: &dyn TextMeasurer,
        style: &TextStyle,
        geometry: HtmlTextGeometryDeclarations,
    ) -> Option<f64> {
        if !geometry.is_empty() {
            return None;
        }
        let cached = self.cached_raw_width.as_ref()?;
        let key = measurement_reuse_key(measurer, TextMeasurementOperation::Wrapped)?;
        (cached.wrapped_key == key && cached.style.matches(style)).then_some(cached.raw_width)
    }

    pub fn xhtml(&self) -> Cow<'_, str> {
        match &self.content {
            PreparedFlowchartHtmlContent::Plain => Cow::Owned(format!("<p>{}</p>", self.source)),
            PreparedFlowchartHtmlContent::Xhtml(xhtml) => Cow::Borrowed(xhtml),
        }
    }

    pub fn matches(&self, source: &str, label_type: &str) -> bool {
        self.source.as_ref() == source && self.label_type.as_ref() == label_type
    }
}

/// Narrows certification to the measured XHTML sink's allocation-only branch. Entity and
/// Unicode paragraphs retain their existing DOM measurement and parser-work accounting.
fn certified_ascii_paragraph<'a>(
    request: &FlowchartLabelMetricsRequest<'a>,
    config: &merman_model::MermaidConfig,
) -> Option<PlainLabelRef<'a>> {
    let raw = request.raw_label;
    let bytes = raw.as_bytes();
    let markdown = request.label_type == "markdown";
    if markdown {
        if !bytes.first().is_some_and(u8::is_ascii_alphanumeric)
            || !bytes.last().is_some_and(u8::is_ascii_alphanumeric)
            || !bytes
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || *byte == b' ')
            || raw.contains("  ")
        {
            return None;
        }
    } else if bytes.is_empty()
        || bytes[0] == b' '
        || bytes[bytes.len() - 1] == b' '
        || !bytes.iter().all(|&byte| {
            (b' '..=b'~').contains(&byte) && !matches!(byte, b'<' | b'>' | b'&' | b'\\')
        })
    {
        return None;
    }
    certify_plain_label(raw, raw, config, markdown)
}

fn native_code_font(
    xhtml: String,
    family: &str,
    owner_bytes: usize,
    work: &OperationWorkMeter,
) -> Result<String, OperationWorkError> {
    use quick_xml::events::Event;

    let font = format!(
        "font-family:{};",
        merman_render_core::xml::escape_attr_display(family)
    );
    let mut reader = quick_xml::Reader::from_str(&xhtml);
    let mut output = String::new();
    let mut cursor = 0;
    let mut retained = owner_bytes.saturating_add(xhtml.len());
    work.charge(1 + xhtml.len() / 64)?;
    loop {
        let start = reader.buffer_position() as usize;
        let (tag, empty) = match reader.read_event() {
            Ok(Event::Start(tag)) => (tag, false),
            Ok(Event::Empty(tag)) => (tag, true),
            Ok(Event::Eof) => break,
            Err(_) => return Ok(xhtml),
            _ => continue,
        };
        let name = tag.name();
        if !matches!(name.as_ref(), "code" | "kbd" | "samp" | "tt") {
            continue;
        }
        work.charge(1)?;
        retained = retained.saturating_add(font.len()).saturating_add(9);
        work.preflight_prepared_text_retained_bytes(retained)?;
        let mut styled = quick_xml::events::BytesStart::new(name.as_ref());
        let mut style = font.clone();
        for attr in tag.attributes() {
            let Ok(attr) = attr else {
                return Ok(xhtml);
            };
            if attr.key.as_ref() == "style" {
                style.push_str(&attr.value);
            } else {
                styled.push_attribute(attr);
            }
        }
        styled.push_attribute(quick_xml::events::attributes::Attribute {
            key: quick_xml::name::QName("style"),
            value: std::borrow::Cow::Borrowed(&style),
        });
        output.push_str(&xhtml[cursor..start]);
        output.push('<');
        output.push_str(styled.as_ref());
        if empty {
            output.push('/');
        }
        output.push('>');
        cursor = reader.buffer_position() as usize;
    }
    if cursor == 0 {
        return Ok(xhtml);
    }
    output.push_str(&xhtml[cursor..]);
    Ok(output)
}

#[derive(Debug)]
pub struct PreparedFlowchartMathLabel {
    occurrence_id: PreparedMathOccurrenceId,
    source: Arc<str>,
    style: TextStyle,
    foreground: FlowchartTerminalForeground,
    max_width_bits: Option<u64>,
    wrap_mode: WrapMode,
    outcome: MathPreparationOutcome,
    expected_terminal_emissions: usize,
    retained_reservation: RefCell<Option<PreparedTextRetainedReservation>>,
}

impl PreparedFlowchartMathLabel {
    #[allow(
        clippy::too_many_arguments,
        reason = "Bind the original Flow label occurrence, effective style, math backend, and operation meter"
    )]
    pub fn prepare(
        owner: FlowchartSvgLabelOwner,
        render_id: &str,
        request: &FlowchartLabelMetricsRequest<'_>,
        metrics_style: &TextStyle,
        foreground: &FlowchartTerminalForeground,
        has_source_typography: bool,
        (backend, compact_math): (
            Option<&ConfiguredMathBackend>,
            Option<merman_render_core::math::NativeMathFallbackPolicy>,
        ),
        work_meter: Option<&Arc<OperationWorkMeter>>,
    ) -> Result<Option<Self>, OperationWorkError> {
        let Some(work_meter) = work_meter else {
            return Ok(None);
        };
        let recorded_id_bytes = if has_source_typography {
            FLOWCHART_RENDER_ID_RECORD_BYTES.saturating_add(render_id.len())
        } else {
            0
        };
        let owner_retained_bytes =
            Self::owner_retained_bytes(request.raw_label, metrics_style, foreground, render_id)
                .saturating_sub(recorded_id_bytes);
        let occurrence_id = owner.prepared_math_occurrence_id();
        let source: Arc<str> = request.raw_label.into();
        let outcome = match backend {
            Some(backend) => backend.prepare(
                PrepareMathLabelRequest::flowchart(
                    &source,
                    request.config,
                    metrics_style,
                    foreground.value(),
                    request.max_width_px,
                    request.wrap_mode,
                )
                .with_text_measurer(request.measurer)
                .with_native_vectors(compact_math)
                .with_occurrence_id(&occurrence_id)
                .with_shared_source(&source)
                .with_owner_retained_bytes(owner_retained_bytes),
                work_meter,
            )?,
            None => {
                MathPreparationOutcome::Unavailable(MathPreparationUnavailable::BackendUnavailable)
            }
        };
        let retained_bytes = Self::retained_bytes_without_reservation(
            &source,
            metrics_style,
            foreground,
            render_id,
            &occurrence_id,
            &outcome,
        )
        .saturating_sub(recorded_id_bytes);
        let reservation = work_meter.reserve_prepared_text_retained_bytes(retained_bytes)?;
        Ok(Some(Self {
            occurrence_id,
            source,
            style: metrics_style.clone(),
            foreground: foreground.clone(),
            max_width_bits: normalized_label_width_bits(request.max_width_px),
            wrap_mode: request.wrap_mode,
            outcome,
            // One semantic Flowchart/Swimlane label owner maps to one terminal label.
            expected_terminal_emissions: usize::from(request.wrap_mode == WrapMode::HtmlLike),
            retained_reservation: RefCell::new(Some(reservation)),
        }))
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn outcome(&self) -> &MathPreparationOutcome {
        &self.outcome
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn foreground(&self) -> &FlowchartTerminalForeground {
        &self.foreground
    }

    pub fn matches(
        &self,
        source: &str,
        style: &TextStyle,
        foreground: &str,
        max_width_px: Option<f64>,
        wrap_mode: WrapMode,
    ) -> bool {
        self.source.as_ref() == source
            && self.style.font_family == style.font_family
            && self.style.font_size.to_bits() == style.font_size.to_bits()
            && self.style.font_weight == style.font_weight
            && self.style.font_style == style.font_style
            && self.foreground.value() == foreground
            && self.max_width_bits == normalized_label_width_bits(max_width_px)
            && self.wrap_mode == wrap_mode
    }

    pub fn owner_retained_bytes(
        source: &str,
        style: &TextStyle,
        foreground: &FlowchartTerminalForeground,
        render_id: &str,
    ) -> usize {
        let mut bytes = std::mem::size_of::<Self>();
        for retained in [
            source.len(),
            style.font_family.as_ref().map_or(0, String::len),
            style.font_weight.as_ref().map_or(0, String::len),
            style.font_style.as_ref().map_or(0, String::len),
            foreground.value().len(),
            FLOWCHART_RENDER_ID_RECORD_BYTES,
            render_id.len(),
            FLOWCHART_PREPARED_OWNER_SLOT_BYTES,
        ] {
            bytes = bytes.saturating_add(retained);
        }
        bytes
    }

    pub fn retained_bytes_without_reservation(
        source: &str,
        style: &TextStyle,
        foreground: &FlowchartTerminalForeground,
        render_id: &str,
        occurrence_id: &PreparedMathOccurrenceId,
        outcome: &MathPreparationOutcome,
    ) -> usize {
        let owner_bytes = Self::owner_retained_bytes(source, style, foreground, render_id);
        outcome.prepared().map_or_else(
            || owner_bytes.saturating_add(occurrence_id.as_str().len()),
            |artifact| owner_bytes.saturating_add(artifact.retained_bytes()),
        )
    }

    fn terminal_expectation(&self) -> Option<PreparedMathExpectation> {
        let expected_emissions = self.expected_terminal_emissions;
        if expected_emissions == 0 {
            return None;
        }
        match &self.outcome {
            MathPreparationOutcome::Prepared(prepared) => prepared.expectation(expected_emissions),
            MathPreparationOutcome::Unavailable(MathPreparationUnavailable::NotMath) => None,
            MathPreparationOutcome::Unavailable(_) => Some(
                PreparedMathExpectation::unavailable(
                    self.occurrence_id.clone(),
                    expected_emissions,
                )
                .with_fallback_source(Arc::clone(&self.source)),
            ),
        }
    }

    fn take_terminal_reservation(&self) -> Option<PreparedTextRetainedReservation> {
        let expectation = self.terminal_expectation()?;
        let mut reservation = self.retained_reservation.borrow_mut().take()?;
        let projection = self
            .outcome
            .prepared()
            .and_then(PreparedMathLabel::native_projection)
            .map(Arc::as_ref);
        reservation.reconcile_downward(PreparedMathEvidenceLease::retained_entry_bytes(
            &expectation,
            projection,
        ));
        Some(reservation)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub enum FlowchartPreparedLabelResolution<'a> {
    #[default]
    NotPrepared,
    PreparedMath(&'a PreparedMathLabel),
    PreparedHtml(&'a PreparedFlowchartHtmlLabel),
    PreparedHtmlWithDeclinedMath {
        html: &'a PreparedFlowchartHtmlLabel,
        occurrence_id: &'a PreparedMathOccurrenceId,
    },
    Unavailable(MathPreparationUnavailable),
    DeclinedMath {
        reason: MathPreparationUnavailable,
        occurrence_id: &'a PreparedMathOccurrenceId,
    },
}

/// Immutable render-side index. It is private to a single prepared Flowchart family artifact.
#[derive(Debug, Default)]
pub struct FlowchartSvgLabelSidecar {
    _render_id_reservations: FlowchartSvgLabelSlots<PreparedTextRetainedReservation>,
    _shared_typography_reservations: FlowchartSvgLabelSlots<PreparedTextRetainedReservation>,
    node_source_typography: FlowchartSvgLabelSlots<Arc<FlowchartNodeSourceTypography>>,
    node_geometry: FlowchartSvgLabelSlots<PreparedFlowchartNodeGeometry>,
    sources: FlowchartSvgLabelSlots<FlowchartSvgLabelSourceEntry>,
    prepared: FlowchartSvgLabelSlots<PreparedFlowchartSvgLabel>,
    math: FlowchartSvgLabelSlots<PreparedFlowchartMathLabel>,
    html: FlowchartSvgLabelSlots<PreparedFlowchartHtmlLabel>,
    group_title_markdown: FlowchartSvgLabelRoleSlots<PreparedFlowchartGroupTitle>,
    base_typography: Option<FlowchartBaseTypographyPlan>,
    node_render_ids: FlowchartSvgLabelRoleSlots<Box<str>>,
    node_owner_by_id: OnceLock<FxHashMap<String, FlowchartSvgLabelOwner>>,
    empty_subgraph_owner_by_id: FxHashMap<String, FlowchartSvgLabelOwner>,
    #[cfg(any(test, feature = "test-support"))]
    edge_owner_by_id: FxHashMap<String, FlowchartSvgLabelOwner>,
    subgraph_title_owner_by_id: FxHashMap<String, FlowchartSvgLabelOwner>,
    swimlane_node_owner_by_id: FxHashMap<String, FlowchartSvgLabelOwner>,
    #[cfg(any(test, feature = "test-support"))]
    swimlane_edge_owner_by_id: FxHashMap<String, FlowchartSvgLabelOwner>,
    swimlane_group_title_owner_by_id: FxHashMap<String, FlowchartSvgLabelOwner>,
    prepared_resource_error: Option<ResourceLimitExceeded>,
    prepared_work_error: Option<OperationWorkError>,
    #[cfg(any(test, feature = "test-support"))]
    prepared_hits_by_owner: Mutex<FxHashMap<FlowchartSvgLabelOwner, usize>>,
    #[cfg(any(test, feature = "test-support"))]
    source_plans_by_owner: Mutex<FxHashMap<FlowchartSvgLabelOwner, usize>>,
}

impl FlowchartSvgLabelSidecar {
    pub fn new(
        pending: PendingFlowchartSvgLabels,
        base_typography: Option<FlowchartBaseTypographyPlan>,
        prepared_resource_error: Option<ResourceLimitExceeded>,
        prepared_work_error: Option<OperationWorkError>,
    ) -> Self {
        let PendingFlowchartSvgLabels {
            node_source_typography,
            shared_typography_reservations,
            node_geometry,
            sources,
            prepared,
            math,
            html,
            mut render_ids,
            render_id_reservations,
            group_title_markdown,
        } = pending;
        let node_render_ids = std::mem::take(&mut render_ids.nodes);
        let mut sidecar = Self {
            _render_id_reservations: render_id_reservations,
            _shared_typography_reservations: shared_typography_reservations,
            node_source_typography,
            node_geometry,
            sources,
            prepared,
            math,
            html,
            group_title_markdown,
            base_typography,
            node_render_ids,
            prepared_resource_error,
            prepared_work_error,
            ..Self::default()
        };
        render_ids.for_each(|owner, render_id| {
            let render_id = render_id.into_string();
            match owner {
                FlowchartSvgLabelOwner::Node(_) => {}
                FlowchartSvgLabelOwner::EmptySubgraphNode(_) => {
                    insert_last_owner(&mut sidecar.empty_subgraph_owner_by_id, render_id, owner);
                }
                FlowchartSvgLabelOwner::Edge(_) => {
                    #[cfg(any(test, feature = "test-support"))]
                    insert_last_owner(&mut sidecar.edge_owner_by_id, render_id, owner);
                }
                FlowchartSvgLabelOwner::SubgraphTitle(_) => {
                    // Parsed models have unique group ids. Preserve the canonical first title
                    // owner for public typed models that explicitly contain duplicate groups.
                    insert_first_owner(&mut sidecar.subgraph_title_owner_by_id, render_id, owner);
                }
                FlowchartSvgLabelOwner::SwimlaneNode(_) => {
                    insert_last_owner(&mut sidecar.swimlane_node_owner_by_id, render_id, owner);
                }
                FlowchartSvgLabelOwner::SwimlaneEdgeLabel(_) => {
                    #[cfg(any(test, feature = "test-support"))]
                    insert_last_owner(&mut sidecar.swimlane_edge_owner_by_id, render_id, owner);
                }
                FlowchartSvgLabelOwner::SwimlaneGroupTitle(_) => {
                    insert_first_owner(
                        &mut sidecar.swimlane_group_title_owner_by_id,
                        render_id,
                        owner,
                    );
                }
            }
        });
        sidecar
    }

    pub fn prepared_resource_error(&self) -> Option<&ResourceLimitExceeded> {
        self.prepared_resource_error.as_ref()
    }

    pub fn prepared_work_error(&self) -> Option<&OperationWorkError> {
        self.prepared_work_error.as_ref()
    }

    pub fn base_typography(&self) -> Option<&FlowchartBaseTypographyPlan> {
        self.base_typography.as_ref()
    }

    pub fn prepared_math_evidence(&self) -> PreparedMathEvidenceLease {
        let entries = self
            .math
            .iter()
            .filter_map(|entry| {
                Some((
                    entry.terminal_expectation()?,
                    entry
                        .outcome
                        .prepared()
                        .and_then(PreparedMathLabel::native_projection)
                        .cloned(),
                    entry.take_terminal_reservation(),
                ))
            })
            .collect();
        PreparedMathEvidenceLease::with_entry_reservations(entries)
    }

    fn node_owner_index(&self) -> &FxHashMap<String, FlowchartSvgLabelOwner> {
        self.node_owner_by_id.get_or_init(|| {
            let mut map = FxHashMap::with_capacity_and_hasher(
                self.node_render_ids.entries.len(),
                Default::default(),
            );
            for (index, render_id) in &self.node_render_ids.entries {
                insert_last_owner(
                    &mut map,
                    render_id.as_ref().to_owned(),
                    FlowchartSvgLabelOwner::Node(*index),
                );
            }
            map
        })
    }

    pub fn node_owner(&self, node_id: &str, swimlane: bool) -> Option<FlowchartSvgLabelOwner> {
        if swimlane {
            self.swimlane_node_owner_by_id.get(node_id).copied()
        } else {
            if !self.empty_subgraph_owner_by_id.is_empty()
                && let Some(&owner) = self.empty_subgraph_owner_by_id.get(node_id)
            {
                return Some(owner);
            }
            if let Some(&owner) = self.node_owner_index().get(node_id) {
                return Some(owner);
            }
            if !self.subgraph_title_owner_by_id.is_empty() {
                // Collapsed groups emit a node while retaining their prepared title owner.
                return self.subgraph_title_owner_by_id.get(node_id).copied();
            }
            None
        }
    }

    /// O(1) dense lookup for flat unique-indexed Flowchart graphs without materializing
    /// `node_owner_by_id`. Falls back to [`Self::node_owner`] whenever the graph is not a dense
    /// 1:1 prefix or contains empty subgraphs.
    pub(crate) fn node_owner_for_dense_slot(
        &self,
        model_node_count: usize,
        has_unique_node_index: bool,
        ordinal: usize,
        node_id: &str,
        swimlane: bool,
    ) -> Option<FlowchartSvgLabelOwner> {
        if !swimlane
            && has_unique_node_index
            && self.empty_subgraph_owner_by_id.is_empty()
            && self.node_render_ids.is_dense_prefix(model_node_count)
            && self
                .node_render_ids
                .entries
                .get(ordinal)
                .is_some_and(|(_, id)| id.as_ref() == node_id)
        {
            return Some(FlowchartSvgLabelOwner::Node(ordinal));
        }
        self.node_owner(node_id, swimlane)
    }

    pub fn node_source_style(
        &self,
        owner: FlowchartSvgLabelOwner,
    ) -> Option<&Arc<FlowchartNodeSourceTypography>> {
        self.node_source_typography.get(owner)
    }

    pub(crate) fn group_title_markdown(
        &self,
        owner: FlowchartSvgLabelOwner,
    ) -> Option<&[FlowchartSvgMarkdownLine]> {
        let FlowchartSvgLabelOwner::SubgraphTitle(ordinal) = owner else {
            return None;
        };
        Some(&self.group_title_markdown.get(ordinal)?.lines)
    }

    pub fn node_geometry(
        &self,
        node_id: &str,
        swimlane: bool,
    ) -> Option<PreparedFlowchartNodeGeometry> {
        self.node_geometry_for_owner(self.node_owner(node_id, swimlane)?)
    }

    pub(crate) fn node_geometry_for_owner(
        &self,
        owner: FlowchartSvgLabelOwner,
    ) -> Option<PreparedFlowchartNodeGeometry> {
        self.node_geometry.get(owner).copied()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn edge_owner(&self, edge_id: &str, swimlane: bool) -> Option<FlowchartSvgLabelOwner> {
        if swimlane {
            self.swimlane_edge_owner_by_id.get(edge_id).copied()
        } else {
            self.edge_owner_by_id.get(edge_id).copied()
        }
    }

    pub fn subgraph_title_owner(&self, subgraph_id: &str) -> Option<FlowchartSvgLabelOwner> {
        self.subgraph_title_owner_by_id.get(subgraph_id).copied()
    }

    pub fn swimlane_group_title_owner(&self, subgraph_id: &str) -> Option<FlowchartSvgLabelOwner> {
        self.swimlane_group_title_owner_by_id
            .get(subgraph_id)
            .copied()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn prepared_math(
        &self,
        owner: FlowchartSvgLabelOwner,
        raw_source: &str,
    ) -> FlowchartPreparedLabelResolution<'_> {
        let Some(prepared) = self
            .math
            .get(owner)
            .filter(|prepared| prepared.source.as_ref() == raw_source)
        else {
            return FlowchartPreparedLabelResolution::NotPrepared;
        };
        Self::resolve_prepared_math(prepared)
    }

    pub fn prepared_label_for_terminal(
        &self,
        owner: FlowchartSvgLabelOwner,
        raw_source: &str,
    ) -> FlowchartPreparedLabelResolution<'_> {
        let prepared_math = self.math.get(owner).filter(|prepared| {
            prepared.expected_terminal_emissions != 0 && prepared.source.as_ref() == raw_source
        });
        if let Some(artifact) = prepared_math.and_then(|prepared| prepared.outcome.prepared()) {
            return FlowchartPreparedLabelResolution::PreparedMath(artifact);
        }
        let declined_occurrence = prepared_math.and_then(|prepared| {
            matches!(
                prepared.outcome,
                MathPreparationOutcome::Unavailable(reason)
                    if reason != MathPreparationUnavailable::NotMath
            )
            .then_some(&prepared.occurrence_id)
        });
        if let Some(prepared) = self
            .html
            .get(owner)
            .filter(|prepared| prepared.source.as_ref() == raw_source)
        {
            return match declined_occurrence {
                Some(occurrence_id) => {
                    FlowchartPreparedLabelResolution::PreparedHtmlWithDeclinedMath {
                        html: prepared,
                        occurrence_id,
                    }
                }
                None => FlowchartPreparedLabelResolution::PreparedHtml(prepared),
            };
        }
        let Some(prepared) = prepared_math else {
            return FlowchartPreparedLabelResolution::NotPrepared;
        };
        match &prepared.outcome {
            MathPreparationOutcome::Prepared(artifact) => {
                FlowchartPreparedLabelResolution::PreparedMath(artifact)
            }
            MathPreparationOutcome::Unavailable(MathPreparationUnavailable::NotMath) => {
                FlowchartPreparedLabelResolution::Unavailable(MathPreparationUnavailable::NotMath)
            }
            MathPreparationOutcome::Unavailable(reason) => {
                FlowchartPreparedLabelResolution::DeclinedMath {
                    reason: *reason,
                    occurrence_id: &prepared.occurrence_id,
                }
            }
        }
    }

    #[cfg(all(
        feature = "native-compact",
        any(
            feature = "diagram-swimlane",
            feature = "layout-dagre",
            feature = "layout-elk",
            feature = "layout-shoal-flat"
        )
    ))]
    pub(crate) fn compact_math(
        &self,
        owner: FlowchartSvgLabelOwner,
        source: &str,
    ) -> Option<&PreparedMathLabel> {
        self.math
            .get(owner)
            .filter(|prepared| prepared.source.as_ref() == source)?
            .outcome
            .prepared()
    }

    #[cfg(any(test, feature = "test-support"))]
    fn resolve_prepared_math(
        prepared: &PreparedFlowchartMathLabel,
    ) -> FlowchartPreparedLabelResolution<'_> {
        match &prepared.outcome {
            MathPreparationOutcome::Prepared(artifact) => {
                FlowchartPreparedLabelResolution::PreparedMath(artifact)
            }
            MathPreparationOutcome::Unavailable(reason) => {
                FlowchartPreparedLabelResolution::Unavailable(*reason)
            }
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn prepared_math_arc(
        &self,
        owner: FlowchartSvgLabelOwner,
        raw_source: &str,
    ) -> Option<&Arc<PreparedMathLabel>> {
        self.math
            .get(owner)
            .filter(|prepared| prepared.source.as_ref() == raw_source)
            .and_then(|prepared| match &prepared.outcome {
                MathPreparationOutcome::Prepared(artifact) => Some(artifact),
                MathPreparationOutcome::Unavailable(_) => None,
            })
    }

    fn prepared_wrapping(
        &self,
        owner: FlowchartSvgLabelOwner,
        raw_source: &str,
        binding: &FlowchartSvgLabelWrapBindingRequest<'_>,
    ) -> Option<(&FlowchartSvgLabelSource, &PreparedFlowchartSvgLabel)> {
        let prepared = self
            .source_entry(owner, raw_source)
            .map(FlowchartSvgLabelSourceEntry::source)
            .zip(
                self.prepared
                    .get(owner)
                    .filter(|prepared| prepared.matches_wrapping(binding)),
            );
        #[cfg(any(test, feature = "test-support"))]
        if prepared.is_some() {
            let mut hits = self
                .prepared_hits_by_owner
                .lock()
                .expect("prepared-hit test observer lock");
            let owner_hits = hits.entry(owner).or_default();
            *owner_hits = owner_hits.saturating_add(1);
        }
        prepared
    }

    fn source_entry(
        &self,
        owner: FlowchartSvgLabelOwner,
        raw_source: &str,
    ) -> Option<&FlowchartSvgLabelSourceEntry> {
        self.sources
            .get(owner)
            .filter(|source| source.matches(raw_source))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn prepared_hit_count(&self, owner: FlowchartSvgLabelOwner) -> usize {
        self.prepared_hits_by_owner
            .lock()
            .expect("prepared-hit test observer lock")
            .get(&owner)
            .copied()
            .unwrap_or_default()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn with_source_plan_counts(
        mut self,
        counts: FxHashMap<FlowchartSvgLabelOwner, usize>,
    ) -> Self {
        self.source_plans_by_owner = Mutex::new(counts);
        self
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn row_counts(&self) -> (usize, usize) {
        (self.sources.entry_count(), self.prepared.entry_count())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn source_plan_count(&self, owner: FlowchartSvgLabelOwner) -> usize {
        self.source_plans_by_owner
            .lock()
            .expect("source-plan test observer lock")
            .get(&owner)
            .copied()
            .unwrap_or_default()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn prepared_metrics(
        &self,
        owner: FlowchartSvgLabelOwner,
        raw_source: &str,
        measurer: &dyn TextMeasurer,
        style: &TextStyle,
        max_width_px: Option<f64>,
        break_long_words: bool,
        width_mode: FlowchartSvgWidthMode,
    ) -> Option<TextMetrics> {
        let source = self.source_entry(owner, raw_source)?;
        let svg_measurement = FlowchartSvgLabelMeasurementRequest::with_wrapping(
            measurer,
            style,
            style,
            max_width_px,
            source.wrapping_for_request(break_long_words),
            width_mode,
        );
        if !svg_measurement.has_reusable_binding() {
            return None;
        }
        let metrics = svg_measurement.matching_metrics(self.prepared.get(owner)?)?;
        #[cfg(any(test, feature = "test-support"))]
        {
            let mut hits = self
                .prepared_hits_by_owner
                .lock()
                .expect("prepared-hit test observer lock");
            let owner_hits = hits.entry(owner).or_default();
            *owner_hits = owner_hits.saturating_add(1);
        }
        Some(metrics)
    }
}

fn insert_last_owner(
    index: &mut FxHashMap<String, FlowchartSvgLabelOwner>,
    id: String,
    owner: FlowchartSvgLabelOwner,
) {
    match index.get(id.as_str()).copied() {
        Some(current) if current.semantic_index() > owner.semantic_index() => {}
        _ => {
            index.insert(id, owner);
        }
    }
}

fn insert_first_owner(
    index: &mut FxHashMap<String, FlowchartSvgLabelOwner>,
    id: String,
    owner: FlowchartSvgLabelOwner,
) {
    index.entry(id).or_insert(owner);
}

pub enum FlowchartSvgLabelRenderPlan<'a> {
    Prepared {
        source: &'a FlowchartSvgLabelSource,
        measured: &'a PreparedFlowchartSvgLabel,
    },
    Source {
        source: Cow<'a, FlowchartSvgLabelSource>,
        measurer: &'a dyn TextMeasurer,
        style: &'a TextStyle,
        max_width_px: Option<f64>,
        wrapping: FlowchartSvgWrapping,
    },
}

impl<'a> FlowchartSvgLabelRenderPlan<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        sidecar: Option<&'a FlowchartSvgLabelSidecar>,
        owner: Option<FlowchartSvgLabelOwner>,
        raw_source: &str,
        measurer: &'a dyn TextMeasurer,
        style: &'a TextStyle,
        max_width_px: Option<f64>,
        break_long_words: bool,
        width_mode: FlowchartSvgWidthMode,
    ) -> Self {
        Self::new_with_metrics_style(
            sidecar,
            owner,
            raw_source,
            measurer,
            style,
            style,
            max_width_px,
            break_long_words,
            width_mode,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_with_metrics_style(
        sidecar: Option<&'a FlowchartSvgLabelSidecar>,
        owner: Option<FlowchartSvgLabelOwner>,
        raw_source: &str,
        measurer: &'a dyn TextMeasurer,
        wrap_style: &'a TextStyle,
        _metrics_style: &TextStyle,
        max_width_px: Option<f64>,
        break_long_words: bool,
        _width_mode: FlowchartSvgWidthMode,
    ) -> Self {
        // SVG consumers with a measured owner (including compact nodes) inherit its adopted
        // wrapping even when the text measurer could not give layout a reusable key.
        let wrapping = sidecar
            .zip(owner)
            .filter(|(_, owner)| matches!(owner, FlowchartSvgLabelOwner::Node(_)))
            .and_then(|(sidecar, owner)| sidecar.source_entry(owner, raw_source))
            .map_or(
                FlowchartSvgWrapping::Mermaid { break_long_words },
                |source| source.wrapping_for_request(break_long_words),
            );
        Self::new_with_wrapping(
            sidecar,
            owner,
            raw_source,
            measurer,
            wrap_style,
            max_width_px,
            wrapping,
        )
    }

    pub(crate) fn new_with_wrapping(
        sidecar: Option<&'a FlowchartSvgLabelSidecar>,
        owner: Option<FlowchartSvgLabelOwner>,
        raw_source: &str,
        measurer: &'a dyn TextMeasurer,
        wrap_style: &'a TextStyle,
        max_width_px: Option<f64>,
        wrapping: FlowchartSvgWrapping,
    ) -> Self {
        // SVG emission consumes only the prepared source projection and wrapped rows. Final bbox
        // style and width-mode differences therefore must not trigger a second tokenize/wrap pass.
        // Exact metric reuse remains separately guarded by `prepared_metrics`.
        let binding = FlowchartSvgLabelWrapBindingRequest::with_wrapping(
            measurer,
            wrap_style,
            max_width_px,
            wrapping,
        );
        if let Some((source, measured)) =
            sidecar
                .zip(owner)
                .zip(binding.as_ref())
                .and_then(|((sidecar, owner), binding)| {
                    sidecar.prepared_wrapping(owner, raw_source, binding)
                })
        {
            Self::Prepared { source, measured }
        } else {
            let source = sidecar
                .zip(owner)
                .and_then(|(sidecar, owner)| sidecar.source_entry(owner, raw_source))
                .map(FlowchartSvgLabelSourceEntry::source)
                .map_or_else(
                    || Cow::Owned(FlowchartSvgLabelSource::new(raw_source)),
                    Cow::Borrowed,
                );
            Self::Source {
                source,
                measurer,
                style: wrap_style,
                max_width_px,
                wrapping,
            }
        }
    }

    pub fn plain_text(&self) -> &str {
        match self {
            Self::Prepared { source, .. } => source.plain_text(),
            Self::Source { source, .. } => source.plain_text(),
        }
    }

    pub const fn is_prepared(&self) -> bool {
        matches!(self, Self::Prepared { .. })
    }

    pub fn plain_line(&self) -> Option<&str> {
        match self {
            Self::Prepared { measured, .. } => measured.plain_line(),
            Self::Source { .. } => None,
        }
    }

    pub fn wrapped_lines(&self) -> Cow<'_, [Vec<String>]> {
        match self {
            Self::Prepared { measured, .. } => measured.wrapped_lines_cow(),
            Self::Source {
                source,
                measurer,
                style,
                max_width_px,
                wrapping,
            } => Cow::Owned(wrapping.wrapped_lines(source, *measurer, style, *max_width_px)),
        }
    }
}
