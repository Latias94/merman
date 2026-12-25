//! Requirement layout, retained label preparation, styling, and SVG emission.

use indexmap::{Equivalent, IndexMap};
use merman_model::{
    OperationPhase,
    families::requirement::{
        RequirementDiagramModel, RequirementElement, RequirementNode, RequirementRelationship,
    },
};
use merman_render_core::Bounds;
use merman_render_core::{
    Error, LayoutEdge, LayoutLabel, LayoutNode, LayoutPoint, Result,
    graph_layout::{Direction, Rect, Size, direction_from_rank},
    resources::OperationWorkMeter,
    text::{
        TextMeasurer, TextMetrics, TextStyle, WrapMode,
        inline_html::MermaidMarkdownWordType,
        measurement::{MeasurementReuseKey, TextMeasurementOperation, measurement_reuse_key},
    },
};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, collections::HashMap, sync::Arc};

mod config;
mod css_binding;
#[cfg(feature = "layout-dagre")]
mod dagre;
#[cfg(feature = "layout-elk")]
mod elk;
#[cfg(feature = "layout-grid")]
mod grid;
mod html_label;
#[cfg(feature = "layout-layered")]
mod layered;
mod native_theme;
mod preparation;
mod source_typography;
mod svg;
mod theme;
mod typography_admission;

pub use config::RequirementConfigView;
pub use css_binding::RequirementCssBinding;
pub use html_label::sanitize_label_with_sink;
use html_label::{RequirementHtmlLabel, sanitize_label};
use native_theme::RequirementNativeStyle;
pub use preparation::{RequirementLayoutRequest, prepare_layout};
pub use source_typography::RequirementNodeTypography;
#[cfg(feature = "layout-shoal")]
pub use svg::{RequirementCanonicalEdge, RequirementCanonicalEdgePainter};
#[cfg(feature = "native-compact")]
pub use svg::{RequirementCompactRequest, with_native_compact_scene};
pub use svg::{RequirementSvgContext, render_requirement_diagram_svg_model};
pub use theme::RequirementPaintThemePlan;
pub use typography_admission::{unsupported_html_style, unsupported_text_style};

/// Padding on each side of the painted Requirement content.
pub const REQUIREMENT_VIEWPORT_PADDING: f64 = 8.0;
const REQUIREMENT_BOX_PADDING: f64 = 20.0;

#[derive(Debug, Clone, Serialize, Deserialize)]
/// Geometry and routes keyed by layout IDs. If a requirement and an element share a
/// name, the requirement keeps the authored ID and the element gets a generated ID.
pub struct RequirementDiagramLayout {
    pub nodes: Vec<LayoutNode>,
    pub edges: Vec<LayoutEdge>,
    pub bounds: Option<Bounds>,
}

fn requirement_layout_work_units(model: &RequirementDiagramModel) -> usize {
    let source_node_count = model
        .requirements
        .len()
        .saturating_add(model.elements.len());
    let source_edge_count = model.relationships.len();
    let self_loop_count = model
        .relationships
        .iter()
        .filter(|relationship| relationship.src == relationship.dst)
        .count();
    // Keep the legacy admission charge for both parity layouts, including Dagre's loop expansion.
    let node_count = source_node_count.saturating_add(self_loop_count.saturating_mul(2));
    let edge_count = source_edge_count.saturating_add(self_loop_count.saturating_mul(2));
    // Dugong's ranking, crossing, and routing phases repeatedly inspect graph incidence. Charge a
    // deterministic V*E upper bound before constructing the graph rather than exposing a
    // Requirement-specific public threshold.
    node_count
        .saturating_add(edge_count)
        .saturating_add(node_count.saturating_mul(edge_count))
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct RequirementLabelMetrics {
    pub(crate) width: f64,
    pub(crate) height: f64,
    pub(crate) bbox_y: f64,
    pub(crate) max_width_px: i64,
    fit_wrapped: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequirementLabelMeasurementBinding {
    html_labels: bool,
    edge_html_labels: bool,
    font_family: String,
    font_size_bits: u64,
    calculation_font_family: String,
    calculation_font_size_bits: u64,
    dimensions_key: MeasurementReuseKey,
    wrapped_key: MeasurementReuseKey,
    html_terminal_keys: Option<[MeasurementReuseKey; 2]>,
}

impl RequirementLabelMeasurementBinding {
    fn for_measurer(
        settings: &config::RequirementLayoutSettings,
        measurer: &dyn TextMeasurer,
    ) -> Option<Self> {
        // Only the operation-owned built-in route can prove that suppressing the SVG-stage
        // request is unobservable. Host and custom measurers deliberately return no key.
        Some(Self {
            html_labels: settings.html_labels,
            edge_html_labels: settings.edge_html_labels,
            font_family: settings.font_family.clone(),
            font_size_bits: settings.font_size.to_bits(),
            calculation_font_family: settings.calculation_font_family.clone(),
            calculation_font_size_bits: settings.calculation_font_size.to_bits(),
            dimensions_key: measurement_reuse_key(
                measurer,
                TextMeasurementOperation::MermaidCalculateTextDimensions,
            )?,
            wrapped_key: measurement_reuse_key(measurer, TextMeasurementOperation::Wrapped)?,
            html_terminal_keys: if settings.html_labels {
                Some([
                    measurement_reuse_key(measurer, TextMeasurementOperation::WrappedWithRawWidth)?,
                    measurement_reuse_key(measurer, TextMeasurementOperation::HtmlLineHeight)?,
                ])
            } else {
                None
            },
        })
    }

    fn matches(
        &self,
        settings: &config::RequirementLayoutSettings,
        measurer: &dyn TextMeasurer,
    ) -> bool {
        Self::for_measurer(settings, measurer).as_ref() == Some(self)
    }
}

#[derive(Debug)]
pub struct RequirementPreparedArtifact {
    layout: RequirementDiagramLayout,
    render_layout: Option<RequirementDiagramLayout>,
    nodes: HashMap<String, RequirementNodeRenderPlan>,
    edges: RequirementEdgeLabels,
    measurement_binding: Option<RequirementLabelMeasurementBinding>,
    #[cfg(feature = "layout-grid")]
    grid: Option<grid::RequirementGridPaint>,
    #[cfg(feature = "layout-layered")]
    layered: Option<layered::Paint>,
}

impl RequirementPreparedArtifact {
    pub fn layout(&self) -> &RequirementDiagramLayout {
        &self.layout
    }

    pub(crate) fn uses_elk(&self) -> bool {
        self.render_layout.is_some()
    }

    #[cfg(feature = "layout-shoal")]
    pub fn from_shoal(
        layout: RequirementDiagramLayout,
        nodes: HashMap<String, RequirementNodeRenderPlan>,
        edges: RequirementEdgeLabels,
        measurement_binding: Option<RequirementLabelMeasurementBinding>,
    ) -> Self {
        Self {
            layout,
            render_layout: None,
            nodes,
            edges,
            measurement_binding,
            #[cfg(feature = "layout-grid")]
            grid: None,
            #[cfg(feature = "layout-layered")]
            layered: None,
        }
    }

    pub fn render_parts(
        &self,
    ) -> (
        &RequirementDiagramLayout,
        &HashMap<String, RequirementNodeRenderPlan>,
        &RequirementEdgeLabels,
    ) {
        (
            self.render_layout.as_ref().unwrap_or(&self.layout),
            &self.nodes,
            &self.edges,
        )
    }

    pub(crate) fn label_measurements_for_render_with_typography<'a>(
        &self,
        measurer: &'a dyn TextMeasurer,
        binding: &RequirementCssBinding,
    ) -> RequirementRenderLabelMeasurements<'a> {
        let settings = &binding.layout;
        let reuse_prepared = self
            .measurement_binding
            .as_ref()
            .is_some_and(|binding| binding.matches(settings, measurer));

        RequirementRenderLabelMeasurements {
            measurer,
            styles: (!reuse_prepared).then(|| requirement_measurement_styles(settings)),
            reuse_prepared,
        }
    }
}

#[derive(Debug, Clone)]
pub enum RequirementNodeRenderPlan {
    Semantic {
        source_ordinal: usize,
        label: RequirementNodeLabelPlan,
    },
    #[cfg(feature = "layout-dagre")]
    EdgeLabelAnchor,
}

#[derive(Debug, Clone)]
pub struct RequirementNodeLabelPlan {
    pub(crate) lines: Vec<RequirementNodeLabelLine>,
    pub(crate) divider_y_offset: Option<f64>,
    pub(crate) typography: RequirementNodeTypography,
}

#[derive(Debug, Clone)]
pub(crate) struct RequirementNodeLabelLine {
    pub(crate) display_text: String,
    pub(crate) html: Option<Arc<RequirementHtmlLabel>>,
    #[cfg(feature = "layout-shoal")]
    unbroken_html: Option<Arc<RequirementHtmlLabel>>,
    pub(crate) metrics: RequirementLabelMetrics,
    fit_wrap_width_px: Option<i64>,
    pub(crate) y_offset: f64,
    pub(crate) source_index: usize,
    pub(crate) measurement_bold: bool,
    pub(crate) bold: bool,
    pub(crate) keep_centered: bool,
}

/// The directed name in the layout projection. A Dagre loop segment can have a different SVG ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RequirementEdgeIdentity<T> {
    from: T,
    to: T,
    pub name: T,
}

impl<'a> From<&'a LayoutEdge> for RequirementEdgeIdentity<&'a str> {
    fn from(edge: &'a LayoutEdge) -> Self {
        Self {
            from: &edge.from,
            to: &edge.to,
            name: &edge.id,
        }
    }
}

impl RequirementEdgeIdentity<&str> {
    pub fn into_owned(self) -> RequirementEdgeIdentity<String> {
        RequirementEdgeIdentity {
            from: self.from.to_owned(),
            to: self.to.to_owned(),
            name: self.name.to_owned(),
        }
    }
}

impl Equivalent<RequirementEdgeIdentity<String>> for RequirementEdgeIdentity<&str> {
    fn equivalent(&self, key: &RequirementEdgeIdentity<String>) -> bool {
        self.from == key.from && self.to == key.to && self.name == key.name
    }
}

impl<T: Into<String>> RequirementEdgeIdentity<T> {
    pub fn layout_edge(self, points: Vec<LayoutPoint>, label: Option<LayoutLabel>) -> LayoutEdge {
        LayoutEdge {
            id: self.name.into(),
            from: self.from.into(),
            to: self.to.into(),
            from_cluster: None,
            to_cluster: None,
            points,
            label,
            start_label_left: None,
            start_label_right: None,
            end_label_left: None,
            end_label_right: None,
            start_marker: None,
            end_marker: None,
            stroke_dasharray: None,
        }
    }
}

pub type RequirementEdgeLabels =
    IndexMap<RequirementEdgeIdentity<String>, RequirementEdgeLabelPlan>;

#[derive(Debug, Clone)]
pub struct RequirementEdgeLabelPlan {
    pub relationship_type: String,
    pub display_text: String,
    pub rendered_id: String,
    pub has_label: bool,
    pub marker_start: bool,
    pub marker_end: bool,
}

impl RequirementEdgeLabelPlan {
    fn for_relationship(
        relationship: &RequirementRelationship,
        relationship_index: usize,
        display_text: String,
    ) -> Self {
        let contains = relationship.rel_type == "contains";
        Self {
            relationship_type: relationship.rel_type.clone(),
            display_text,
            rendered_id: requirement_edge_id(
                &relationship.src,
                &relationship.dst,
                relationship_index,
            ),
            has_label: true,
            marker_start: contains,
            marker_end: !contains,
        }
    }
}

pub(crate) struct RequirementRenderLabelMeasurements<'a> {
    measurer: &'a dyn TextMeasurer,
    styles: Option<RequirementMeasurementStyles>,
    reuse_prepared: bool,
}

impl RequirementRenderLabelMeasurements<'_> {
    fn resolve(
        &self,
        typography: &RequirementNodeTypography,
        styles: &RequirementMeasurementStyles,
        line: &RequirementNodeLabelLine,
    ) -> Result<Option<RequirementLabelMetrics>> {
        if self.reuse_prepared {
            return Ok(Some(line.metrics));
        }
        // Mermaid 12.3's `requirementBox.addText` performs `calculateTextWidth`/`createText`
        // during SVG emission. Replaying that request keeps host callback order and provenance
        // observable whenever the private built-in binding cannot prove safe reuse.
        Ok(measure_requirement_label_metrics(
            self.measurer,
            typography,
            styles,
            &line.display_text,
            line.html.as_ref().map(|html| html.as_str()),
            line.measurement_bold,
            line.fit_wrap_width_px,
        )?
        .map(|metrics| requirement_node_label_metrics(metrics, styles.node_wrap_mode)))
    }

    pub(crate) fn node_plan_for_render<'a>(
        &self,
        prepared: &'a RequirementNodeLabelPlan,
    ) -> Result<Cow<'a, RequirementNodeLabelPlan>> {
        if self.reuse_prepared {
            return Ok(Cow::Borrowed(prepared));
        }
        let styles = prepared.typography.apply_to(
            self.styles
                .as_ref()
                .expect("opaque Requirement measurements retain their styles"),
        );
        let lines = prepared
            .lines
            .iter()
            .map(|line| {
                let metrics = self
                    .resolve(&prepared.typography, &styles, line)?
                    .ok_or_else(|| Error::InvalidModel {
                        message: format!(
                            "missing Requirement node label measurement for row {}",
                            line.source_index
                        ),
                    })?;
                Ok((line.source_index, line.to_spec(), metrics))
            })
            .collect::<Result<Vec<_>>>()?;
        let (_, _, mut plan) =
            requirement_box_layout_from_measured_lines(lines, 20.0, REQUIREMENT_BOX_PADDING)
                .into_node_plan();
        plan.typography = prepared.typography.clone();
        Ok(Cow::Owned(plan))
    }

    pub(crate) fn measure_edge_label_for_render(
        &self,
        edge: &RequirementEdgeLabelPlan,
    ) -> Option<()> {
        if self.reuse_prepared {
            return Some(());
        }
        let styles = self
            .styles
            .as_ref()
            .expect("opaque Requirement measurements retain their styles");

        measure_requirement_edge_label_metrics(self.measurer, styles, &edge.display_text).map(drop)
    }
}

#[derive(Debug)]
struct RequirementLabelSpec {
    display_text: String,
    html: Option<Arc<RequirementHtmlLabel>>,
    #[cfg(feature = "layout-shoal")]
    unbroken_html: Option<Arc<RequirementHtmlLabel>>,
    fit_wrap_width_px: Option<i64>,
    measurement_bold: bool,
    render_bold: bool,
    keep_centered: bool,
}

impl RequirementNodeLabelLine {
    fn to_spec(&self) -> RequirementLabelSpec {
        RequirementLabelSpec {
            display_text: self.display_text.clone(),
            html: self.html.clone(),
            #[cfg(feature = "layout-shoal")]
            unbroken_html: self.unbroken_html.clone(),
            fit_wrap_width_px: self.fit_wrap_width_px,
            measurement_bold: self.measurement_bold,
            render_bold: self.bold,
            keep_centered: self.keep_centered,
        }
    }
}

pub fn calculate_text_width_like_mermaid_px(
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
    text: &str,
) -> i64 {
    merman_render_core::text::measure_mermaid_text_dimensions(measurer, text, style).width
}

fn measure_requirement_svg_word_lines(
    measurer: &dyn TextMeasurer,
    first_row_measurer: &dyn TextMeasurer,
    lines: &[Vec<(String, MermaidMarkdownWordType)>],
    style: &TextStyle,
) -> (TextMetrics, f64) {
    let (first, remaining) = lines.split_at(lines.len().min(1));
    let (mut metrics, first_bbox_y) =
        merman_render_core::text::measure_svg_markdown_word_lines_with_origin(
            first_row_measurer,
            first,
            style,
            merman_render_core::text::inline_html::SvgTextEntityMode::CreateTextSource,
        );
    let rows_y = |measurer: &dyn TextMeasurer, rows: &[Vec<(String, MermaidMarkdownWordType)>]| {
        rows.iter()
            .enumerate()
            .flat_map(|(row_index, row)| {
                row.iter()
                    .enumerate()
                    .filter_map(move |(word_index, (word, kind))| {
                        let visible =
                            merman_render_core::entities::decode_svg_text_content_entities(word);
                        if merman_render_core::text::trim_html_collapsible_ascii_whitespace(
                            &visible,
                        )
                        .is_empty()
                        {
                            return None;
                        }
                        let text = if word_index == 0 {
                            visible
                        } else {
                            std::borrow::Cow::Owned(format!(" {visible}"))
                        };
                        let face = merman_render_core::text::inline_html::svg_markdown_word_style(
                            style, *kind,
                        );
                        Some(
                            measurer.measure_svg_create_text_bbox_y_offset_px(&text, &face)
                                + row_index as f64 * style.font_size * 1.1,
                        )
                    })
            })
            .reduce(f64::min)
            .unwrap_or(0.0)
    };
    // Match the final styled-word bbox origins, including retained empty rows.
    // Requirement changes only the first row's face after its wrapping probe.
    let Some(first_tail_row) = remaining.iter().position(|row| !row.is_empty()) else {
        if metrics.line_count > 0 {
            metrics.line_count = lines.len();
        }
        return (metrics, first_bbox_y);
    };
    let remaining = &remaining[first_tail_row..];
    let tail = merman_render_core::text::measure_svg_markdown_word_lines(
        measurer,
        remaining,
        style,
        merman_render_core::text::inline_html::SvgTextEntityMode::CreateTextSource,
    );
    let first_y = rows_y(first_row_measurer, first);
    let tail_y = (first_tail_row + 1) as f64 * style.font_size * 1.1 + rows_y(measurer, remaining);
    let bbox_y = if metrics.line_count == 0 {
        tail_y
    } else if tail.line_count == 0 {
        first_y
    } else {
        first_y.min(tail_y)
    };
    metrics.height = if metrics.line_count == 0 {
        tail.height
    } else if tail.line_count == 0 {
        metrics.height
    } else {
        (first_y + metrics.height).max(tail_y + tail.height) - first_y.min(tail_y)
    };
    metrics.width = metrics.width.max(tail.width);
    metrics.line_count = lines.len();
    (metrics, bbox_y)
}

fn measure_requirement_label_metrics(
    measurer: &dyn TextMeasurer,
    typography: &RequirementNodeTypography,
    styles: &RequirementMeasurementStyles,
    display_text: &str,
    prepared_html: Option<&str>,
    bold: bool,
    fit_wrap_width_px: Option<i64>,
) -> Result<Option<RequirementLabelMetrics>> {
    if display_text.trim().is_empty() {
        return Ok(None);
    }

    let html_style = if bold {
        &styles.html_bold
    } else {
        &styles.html_regular
    };
    let wrap_mode = styles.node_wrap_mode;
    let max_width_px = match fit_wrap_width_px {
        Some(width) => width,
        None => merman_render_core::text::measure_mermaid_padded_text_width(
            measurer,
            display_text,
            &styles.calculation,
        )?,
    };
    let max_width = (max_width_px > 0).then_some(max_width_px as f64);
    let (measured, bbox_y, html_width_limited) = if wrap_mode == WrapMode::HtmlLike {
        let html = prepared_html.expect("Requirement HTML labels are prepared before measurement");
        let measure = |width| {
            merman_render_core::text::measure_xhtml_label_fragment_with_terminal_fonts(
                measurer, html, html_style, width,
                // HTML rem units use the host root, independently of SVG/node/probe sizes.
                16.0,
            )
        };
        if let Some(limit) = fit_wrap_width_px.and(max_width) {
            let natural = measure(None);
            if natural.width > limit {
                (measure(max_width), 0.0, true)
            } else {
                (natural, 0.0, false)
            }
        } else {
            (measure(max_width), 0.0, false)
        }
    } else {
        // requirementBox applies inline row styles after createText has wrapped the words.
        let lines = merman_render_core::text::mermaid_markdown_to_wrapped_word_lines(
            measurer,
            display_text,
            html_style,
            max_width,
            wrap_mode,
        );
        let terminal_measurer = typography.svg_terminal_measurer(measurer, bold);
        let (measured, bbox_y) = measure_requirement_svg_word_lines(
            measurer,
            terminal_measurer.as_measurer(),
            &lines,
            html_style,
        );
        (measured, bbox_y, false)
    };
    let height = measured.height.max(1.0);
    let fit_wrapped = fit_wrap_width_px.is_some() && measured.line_count > 1;
    let width = if fit_wrapped && html_width_limited {
        // The wrapping table occupies the requested width even when the measured rows are shorter.
        measured.width.max(max_width_px as f64)
    } else {
        measured.width
    };
    // Requirement's createText widths stay on the existing DOM 1/64px lattice, including
    // plain paragraphs that can now use the prepared-XHTML shortcut. Height keeps host precision.
    let width = merman_render_core::text::round_to_1_64_px(width).max(1.0);

    Ok(Some(RequirementLabelMetrics {
        width,
        height,
        bbox_y,
        max_width_px,
        fit_wrapped,
    }))
}

fn measure_node_row(
    measurer: &dyn TextMeasurer,
    typography: &RequirementNodeTypography,
    styles: &RequirementMeasurementStyles,
    spec: &mut RequirementLabelSpec,
    work: Option<&Arc<OperationWorkMeter>>,
) -> Result<Option<RequirementLabelMetrics>> {
    #[cfg(feature = "layout-shoal")]
    if let Some(source) = spec.unbroken_html.take() {
        spec.html = Some(source);
    }
    let measure = |spec: &RequirementLabelSpec| {
        measure_requirement_label_metrics(
            measurer,
            typography,
            styles,
            &spec.display_text,
            spec.html.as_ref().map(|html| html.as_str()),
            spec.measurement_bold,
            spec.fit_wrap_width_px,
        )
    };
    let metrics = measure(spec)?;
    #[cfg(feature = "layout-shoal")]
    let metrics = if let (Some(metrics), Some(limit), Some(html), Some(work)) =
        (metrics, spec.fit_wrap_width_px, &spec.html, work)
        && metrics.width > limit as f64
    {
        let style = if spec.measurement_bold {
            &styles.html_bold
        } else {
            &styles.html_regular
        };
        if let Some(xhtml) = merman_render_core::text::add_plain_xhtml_emergency_breaks(
            html.as_str(),
            measurer,
            style,
            limit as f64,
            work,
        )? {
            let original = spec
                .html
                .replace(RequirementHtmlLabel::retain(xhtml, work)?);
            match measure(spec)? {
                Some(fitted) if fitted.width < metrics.width => {
                    spec.unbroken_html = original;
                    Some(fitted)
                }
                _ => {
                    spec.html = original;
                    Some(metrics)
                }
            }
        } else {
            Some(metrics)
        }
    } else {
        metrics
    };
    #[cfg(not(feature = "layout-shoal"))]
    let _ = work;
    Ok(metrics.map(|metrics| requirement_node_label_metrics(metrics, styles.node_wrap_mode)))
}

fn requirement_node_label_metrics(
    mut metrics: RequirementLabelMetrics,
    wrap_mode: WrapMode,
) -> RequirementLabelMetrics {
    if wrap_mode == WrapMode::SvgLike {
        // requirementBox.addText expands the SVG bbox before stacking node lines.
        metrics.height += 6.0;
    }
    metrics
}

fn measure_requirement_edge_label_metrics(
    measurer: &dyn TextMeasurer,
    styles: &RequirementMeasurementStyles,
    text: &str,
) -> Option<RequirementLabelMetrics> {
    if text.trim().is_empty() {
        return None;
    }
    let measured = if styles.edge_wrap_mode == WrapMode::HtmlLike {
        merman_render_core::text::measure_markdown_with_inline_styles(
            measurer,
            text,
            &styles.html_regular,
            Some(200.0),
            WrapMode::HtmlLike,
        )
    } else {
        merman_render_core::text::measure_wrapped_markdown_with_inline_styles(
            measurer,
            text,
            &styles.html_regular,
            Some(200.0),
            WrapMode::SvgLike,
        )
    };
    // Shared edge createText adds a background with 2px padding on each side only in SVG mode.
    let padding = if styles.edge_wrap_mode == WrapMode::HtmlLike {
        0.0
    } else {
        4.0
    };
    Some(RequirementLabelMetrics {
        width: (measured.width + padding).max(1.0),
        height: (measured.height + padding).max(1.0),
        bbox_y: 0.0,
        max_width_px: 200,
        fit_wrapped: false,
    })
}

#[derive(Debug, Clone)]
struct RequirementBoxLayout {
    width: f64,
    height: f64,
    lines: Vec<RequirementNodeLabelLine>,
    divider_y_offset: Option<f64>,
}

impl RequirementBoxLayout {
    fn into_node_plan(self) -> (f64, f64, RequirementNodeLabelPlan) {
        (
            self.width,
            self.height,
            RequirementNodeLabelPlan {
                lines: self.lines,
                divider_y_offset: self.divider_y_offset,
                typography: RequirementNodeTypography::default(),
            },
        )
    }
}

fn requirement_box_layout(
    measurer: &dyn TextMeasurer,
    typography: &RequirementNodeTypography,
    styles: &RequirementMeasurementStyles,
    lines: Vec<RequirementLabelSpec>,
    gap: f64,
    padding: f64,
    work: Option<&Arc<OperationWorkMeter>>,
) -> Result<RequirementBoxLayout> {
    // Mirrors Mermaid `requirementBox.ts` label stacking and bbox-based sizing.
    let mut measured_lines = Vec::with_capacity(lines.len());
    for (index, mut line) in lines.into_iter().enumerate() {
        if let Some(metrics) = measure_node_row(measurer, typography, styles, &mut line, work)? {
            measured_lines.push((index, line, metrics));
        }
    }
    Ok(requirement_box_layout_from_measured_lines(
        measured_lines,
        gap,
        padding,
    ))
}

fn requirement_box_layout_from_measured_lines(
    lines: Vec<(usize, RequirementLabelSpec, RequirementLabelMetrics)>,
    gap: f64,
    padding: f64,
) -> RequirementBoxLayout {
    if lines.iter().any(|(_, _, metrics)| metrics.fit_wrapped) {
        return fit_requirement_rows(lines, gap, padding);
    }
    let mut max_w: f64 = 0.0;
    let mut min_y = 0.0;
    let mut max_y = 0.0;
    let mut y_offset = 0.0;
    let mut prepared_lines = Vec::with_capacity(lines.len());
    let mut type_height = 0.0;
    let mut name_height = 0.0;
    let mut has_body = false;

    for (idx, line, metrics) in lines {
        max_w = max_w.max(metrics.width);

        let line_y_offset = match idx {
            0 => {
                min_y = -metrics.height / 2.0;
                max_y = metrics.height / 2.0;
                type_height = metrics.height;
                y_offset = metrics.height;
                0.0
            }
            1 => {
                let top = -metrics.height / 2.0 + y_offset;
                let bottom = metrics.height / 2.0 + y_offset;
                min_y = min_y.min(top);
                max_y = max_y.max(bottom);
                name_height = metrics.height;
                y_offset += metrics.height + gap;
                type_height
            }
            _ => {
                let top = -metrics.height / 2.0 + y_offset;
                let bottom = metrics.height / 2.0 + y_offset;
                min_y = min_y.min(top);
                max_y = max_y.max(bottom);
                y_offset += metrics.height;
                has_body = true;
                y_offset - metrics.height
            }
        };
        prepared_lines.push(requirement_row(idx, line, metrics, line_y_offset));
    }

    let bbox_h = (max_y - min_y).max(1.0);

    RequirementBoxLayout {
        width: (max_w + padding).max(1.0),
        height: (bbox_h + padding).max(1.0),
        lines: prepared_lines,
        divider_y_offset: has_body.then_some(type_height + name_height + gap),
    }
}

fn fit_requirement_rows(
    rows: Vec<(usize, RequirementLabelSpec, RequirementLabelMetrics)>,
    gap: f64,
    padding: f64,
) -> RequirementBoxLayout {
    let mut width = 0.0_f64;
    let mut top = padding / 2.0;
    let mut divider_y_offset = None;
    let lines = rows
        .into_iter()
        .map(|(index, line, metrics)| {
            if index > 1 && divider_y_offset.is_none() {
                divider_y_offset = Some(top + gap / 2.0);
                top += gap;
            }
            width = width.max(metrics.width);
            // SVG bbox offsets vary with the wrapped words and terminal font.
            let y_offset = top + metrics.height / 2.0 - metrics.bbox_y - padding;
            top += metrics.height;
            requirement_row(index, line, metrics, y_offset)
        })
        .collect();
    RequirementBoxLayout {
        width: (width + padding).max(1.0),
        height: (top + padding / 2.0).max(1.0),
        lines,
        divider_y_offset,
    }
}

fn requirement_row(
    source_index: usize,
    line: RequirementLabelSpec,
    metrics: RequirementLabelMetrics,
    y_offset: f64,
) -> RequirementNodeLabelLine {
    RequirementNodeLabelLine {
        display_text: line.display_text,
        html: line.html,
        #[cfg(feature = "layout-shoal")]
        unbroken_html: line.unbroken_html,
        metrics,
        fit_wrap_width_px: line.fit_wrap_width_px,
        y_offset,
        source_index,
        measurement_bold: line.measurement_bold,
        bold: line.render_bold,
        keep_centered: line.keep_centered,
    }
}

fn requirement_edge_id(src: &str, dst: &str, idx: usize) -> String {
    format!("{src}-{dst}-{idx}")
}

fn prefixed_nonempty_line(prefix: &str, value: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        String::new()
    } else {
        format!("{prefix}{value}")
    }
}

fn node_label_spec(
    display_text: String,
    measurement_bold: bool,
    render_bold: bool,
    keep_centered: bool,
) -> RequirementLabelSpec {
    RequirementLabelSpec {
        display_text,
        html: None,
        #[cfg(feature = "layout-shoal")]
        unbroken_html: None,
        fit_wrap_width_px: None,
        measurement_bold,
        render_bold,
        keep_centered,
    }
}

fn prepare_requirement_label_specs(
    mut lines: Vec<RequirementLabelSpec>,
    html_labels: bool,
    config: &merman_model::MermaidConfig,
    work_meter: &Arc<OperationWorkMeter>,
) -> Result<Vec<RequirementLabelSpec>> {
    for line in &mut lines {
        if line.display_text.trim().is_empty() {
            continue;
        }
        if html_labels {
            line.html = Some(RequirementHtmlLabel::prepare(
                &line.display_text,
                config,
                work_meter,
            )?);
        } else if line.fit_wrap_width_px.is_some() {
            // Measure and emit the same word stream when a body width is fixed by Shoal.
            work_meter.charge(line.display_text.len())?;
            line.display_text = sanitize_label(&line.display_text, config);
            work_meter.charge(line.display_text.len())?;
        }
    }
    Ok(lines)
}

fn requirement_node_label_specs(
    node: &RequirementNode,
    text_wrap_width_px: Option<i64>,
) -> Vec<RequirementLabelSpec> {
    let mut labels = vec![
        node_label_spec(
            format!("&lt;&lt;{}&gt;&gt;", node.node_type),
            false,
            false,
            true,
        ),
        node_label_spec(node.name.clone(), true, true, true),
        node_label_spec(
            prefixed_nonempty_line("ID: ", &node.requirement_id),
            false,
            false,
            false,
        ),
        node_label_spec(
            prefixed_nonempty_line("Text: ", &node.text),
            false,
            false,
            false,
        ),
        node_label_spec(
            prefixed_nonempty_line("Risk: ", &node.risk),
            false,
            false,
            false,
        ),
        node_label_spec(
            prefixed_nonempty_line("Verification: ", &node.verify_method),
            false,
            false,
            false,
        ),
    ];
    for label in &mut labels[1..] {
        label.fit_wrap_width_px = text_wrap_width_px;
    }
    labels
}

fn element_node_label_specs(
    node: &RequirementElement,
    text_wrap_width_px: Option<i64>,
) -> Vec<RequirementLabelSpec> {
    let mut labels = vec![
        node_label_spec("&lt;&lt;Element&gt;&gt;".to_string(), false, false, true),
        node_label_spec(node.name.clone(), true, true, true),
        node_label_spec(
            prefixed_nonempty_line("Type: ", &node.element_type),
            false,
            false,
            false,
        ),
        node_label_spec(
            prefixed_nonempty_line("Doc Ref: ", &node.doc_ref),
            false,
            false,
            false,
        ),
    ];
    for label in &mut labels[1..] {
        label.fit_wrap_width_px = text_wrap_width_px;
    }
    labels
}

pub fn requirement_node_label_sources(node: &RequirementNode) -> impl Iterator<Item = String> {
    requirement_node_label_specs(node, None)
        .into_iter()
        .map(|line| line.display_text)
}

pub fn element_node_label_sources(node: &RequirementElement) -> impl Iterator<Item = String> {
    element_node_label_specs(node, None)
        .into_iter()
        .map(|line| line.display_text)
}

#[derive(Clone)]
pub struct RequirementMeasurementStyles {
    node_wrap_mode: WrapMode,
    edge_wrap_mode: WrapMode,
    html_regular: TextStyle,
    html_bold: TextStyle,
    calculation: TextStyle,
}

fn requirement_measurement_styles(
    settings: &config::RequirementLayoutSettings,
) -> RequirementMeasurementStyles {
    let font_family = Some(settings.font_family.clone());
    RequirementMeasurementStyles {
        node_wrap_mode: if settings.html_labels {
            WrapMode::HtmlLike
        } else {
            WrapMode::SvgLike
        },
        edge_wrap_mode: if settings.edge_html_labels {
            WrapMode::HtmlLike
        } else {
            WrapMode::SvgLike
        },
        html_regular: TextStyle {
            font_family: font_family.clone(),
            font_size: settings.font_size,
            font_weight: None,
            font_style: None,
        },
        html_bold: TextStyle {
            font_family,
            font_size: settings.font_size,
            font_weight: Some("bold".to_string()),
            font_style: None,
        },
        calculation: TextStyle {
            font_family: Some(settings.calculation_font_family.clone()),
            font_size: settings.calculation_font_size,
            font_weight: None,
            font_style: None,
        },
    }
}

pub struct MeasuredRequirementNode {
    pub width: f64,
    pub height: f64,
    source_ordinal: usize,
    label: RequirementNodeLabelPlan,
}

#[cfg(feature = "layout-shoal")]
fn card_text_width(card_width: f64, font_size: f64) -> i64 {
    // Keep room for multiple full-em glyphs before inserting emergency wrap points.
    (card_width - REQUIREMENT_BOX_PADDING)
        .floor()
        .max((font_size * 3.0).ceil())
        .max(1.0) as i64
}

impl MeasuredRequirementNode {
    #[cfg(feature = "layout-shoal")]
    pub fn source_ordinal(&self) -> usize {
        self.source_ordinal
    }

    /// Reflows rows whose measured text exceeds the narrower Shoal card allocation.
    #[cfg(feature = "layout-shoal")]
    pub fn fit_shoal_width(
        &self,
        card_width: f64,
        measurer: &dyn TextMeasurer,
        styles: &RequirementMeasurementStyles,
        work: &Arc<OperationWorkMeter>,
    ) -> Result<Option<Self>> {
        if self.width <= card_width {
            return Ok(None);
        }
        let typography = &self.label.typography;
        let styles = typography.apply_to(styles);
        let limit = card_text_width(card_width, styles.html_regular.font_size);
        let mut rows = Vec::new();
        rows.try_reserve_exact(self.label.lines.len())
            .map_err(|_| Error::LayoutAllocationFailed { backend: "shoal" })?;
        for line in &self.label.lines {
            work.charge(line.display_text.len())?;
            let mut spec = line.to_spec();
            let mut metrics = line.metrics;
            if spec.fit_wrap_width_px.is_some_and(|old| old > limit) && metrics.width > limit as f64
            {
                spec.fit_wrap_width_px = Some(limit);
                if let Some(measured) =
                    measure_node_row(measurer, typography, &styles, &mut spec, Some(work))?
                {
                    metrics = measured;
                }
            }
            rows.push((line.source_index, spec, metrics));
        }
        work.checkpoint(OperationPhase::Layout)?;
        let (width, height, mut label) =
            requirement_box_layout_from_measured_lines(rows, 20.0, REQUIREMENT_BOX_PADDING)
                .into_node_plan();
        label.typography = typography.clone();
        Ok((width < self.width).then_some(Self {
            width,
            height,
            source_ordinal: self.source_ordinal,
            label,
        }))
    }

    pub fn into_render_plan(self) -> RequirementNodeRenderPlan {
        RequirementNodeRenderPlan::Semantic {
            source_ordinal: self.source_ordinal,
            label: self.label,
        }
    }
}

pub struct RequirementMeasurements<'a> {
    pub direction: Direction,
    pub nodes: IndexMap<Cow<'a, str>, MeasuredRequirementNode>,
    pub styles: RequirementMeasurementStyles,
    pub binding: Option<RequirementLabelMeasurementBinding>,
}

/// Resolves a bare relationship name against the final declarations. Like Mermaid's
/// RequirementDB.getData, a requirement takes precedence over a same-named element.
/// Only borrowed keys are authored names; owned keys address displaced elements in layout.
pub fn relationship_node_index(
    nodes: &IndexMap<Cow<'_, str>, MeasuredRequirementNode>,
    name: &str,
) -> Option<usize> {
    let (index, id, _) = nodes.get_full(name)?;
    matches!(id, Cow::Borrowed(_)).then_some(index)
}

pub fn measure_requirement<'a>(
    model: &'a RequirementDiagramModel,
    config: &merman_model::MermaidConfig,
    text_measurer: &dyn TextMeasurer,
    settings: &config::RequirementLayoutSettings,
    work_meter: &Arc<OperationWorkMeter>,
) -> Result<RequirementMeasurements<'a>> {
    let binding = RequirementLabelMeasurementBinding::for_measurer(settings, text_measurer);
    let styles = requirement_measurement_styles(settings);
    let measure = |source_ordinal, css_styles: &[String], specs: Vec<RequirementLabelSpec>| {
        let typography = RequirementNodeTypography::resolve(css_styles, work_meter)?;
        let node_styles = typography.apply_to(&styles);
        let box_layout = requirement_box_layout(
            text_measurer,
            &typography,
            &node_styles,
            prepare_requirement_label_specs(specs, settings.html_labels, config, work_meter)?,
            20.0,
            REQUIREMENT_BOX_PADDING,
            Some(work_meter),
        )?;
        // Replay terminals from the infallible text measurer before validating the next node.
        work_meter.checkpoint(OperationPhase::Layout)?;
        let (width, height, mut label) = box_layout.into_node_plan();
        label.typography = typography;
        Ok::<_, Error>(MeasuredRequirementNode {
            width,
            height,
            source_ordinal,
            label,
        })
    };
    let mut nodes = IndexMap::new();
    for (ordinal, requirement) in model.requirements.iter().enumerate() {
        if requirement.name.trim().is_empty() {
            return Err(Error::InvalidModel {
                message: format!("missing requirement name label for {}", requirement.name),
            });
        }
        nodes.insert(
            Cow::Borrowed(requirement.name.as_str()),
            measure(
                ordinal,
                &requirement.css_styles,
                requirement_node_label_specs(requirement, settings.text_wrap_width_px),
            )?,
        );
    }
    let mut elements = IndexMap::new();
    for (ordinal, element) in model.elements.iter().enumerate() {
        if element.name.trim().is_empty() {
            return Err(Error::InvalidModel {
                message: format!("missing element name label for {}", element.name),
            });
        }
        elements.insert(
            element.name.as_str(),
            measure(
                model.requirements.len() + ordinal,
                &element.css_styles,
                element_node_label_specs(element, settings.text_wrap_width_px),
            )?,
        );
    }
    let mut aliases = HashMap::new();
    let mut serial = 0usize;
    for &name in elements.keys().filter(|&&name| nodes.contains_key(name)) {
        // Reserve every authored name, including elements declared later. Use a single
        // token to keep these IDs distinct from the legacy relationship and anchor IDs.
        let alias = loop {
            let candidate = format!("requirementElement{serial}");
            serial += 1;
            work_meter.charge(candidate.len())?;
            if !nodes.contains_key(candidate.as_str()) && !elements.contains_key(candidate.as_str())
            {
                break candidate;
            }
        };
        aliases.insert(name, alias);
    }
    nodes.extend(elements.into_iter().map(|(name, node)| {
        let id = aliases.remove(name).map_or(Cow::Borrowed(name), Cow::Owned);
        (id, node)
    }));
    Ok(RequirementMeasurements {
        direction: direction_from_rank(&model.direction),
        nodes,
        styles,
        binding,
    })
}

pub struct MeasuredRequirementEdge<'a> {
    from: &'a str,
    to: &'a str,
    pub label_size: Size,
    pub plan: RequirementEdgeLabelPlan,
}

impl MeasuredRequirementEdge<'_> {
    pub fn identity(&self) -> RequirementEdgeIdentity<&str> {
        RequirementEdgeIdentity {
            from: self.from,
            to: self.to,
            name: &self.plan.rendered_id,
        }
    }

    #[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
    fn parity_label_size(&self) -> Size {
        Size {
            width: self.label_size.width.max(0.0),
            height: self.label_size.height.max(0.0),
        }
    }
}

pub fn missing_relationship_node(terminal: &str, id: &str) -> Error {
    Error::InvalidModel {
        message: format!("relationship {terminal} node not found: {id}"),
    }
}

#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
fn validate_relationship_endpoints(
    relationship: &RequirementRelationship,
    mut has_node: impl FnMut(&str) -> bool,
) -> Result<()> {
    for (terminal, id) in [("src", &relationship.src), ("dst", &relationship.dst)] {
        if !has_node(id) {
            return Err(missing_relationship_node(terminal, id));
        }
    }
    Ok(())
}

pub fn measure_requirement_relationship<'a>(
    relationship: &'a RequirementRelationship,
    index: usize,
    text_measurer: &dyn TextMeasurer,
    styles: &RequirementMeasurementStyles,
) -> Result<MeasuredRequirementEdge<'a>> {
    let display = format!("&lt;&lt;{}&gt;&gt;", relationship.rel_type);
    let metrics = measure_requirement_edge_label_metrics(text_measurer, styles, &display)
        .ok_or_else(|| Error::InvalidModel {
            message: format!(
                "missing relationship label for {} -> {} ({})",
                relationship.src, relationship.dst, relationship.rel_type
            ),
        })?;
    Ok(MeasuredRequirementEdge {
        from: &relationship.src,
        to: &relationship.dst,
        label_size: Size {
            width: metrics.width,
            height: metrics.height,
        },
        plan: RequirementEdgeLabelPlan::for_relationship(relationship, index, display),
    })
}

pub fn requirement_layout_node(id: String, rect: Rect) -> LayoutNode {
    LayoutNode {
        id,
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height,
        is_cluster: false,
        label_width: None,
        label_height: None,
    }
}

#[cfg(any(
    feature = "layout-dagre",
    feature = "layout-elk",
    feature = "layout-grid",
    feature = "layout-layered"
))]
fn requirement_layout_node_from_center(
    id: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> LayoutNode {
    requirement_layout_node(
        id,
        Rect {
            x: x - width / 2.0,
            y: y - height / 2.0,
            width,
            height,
        },
    )
}

#[cfg(any(
    feature = "layout-dagre",
    feature = "layout-elk",
    feature = "layout-grid",
    feature = "layout-layered"
))]
fn bounds_for_nodes_edges(nodes: &[LayoutNode], edges: &[LayoutEdge]) -> Option<Bounds> {
    if nodes.is_empty() && edges.is_empty() {
        return None;
    }
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;

    for n in nodes {
        min_x = min_x.min(n.x);
        min_y = min_y.min(n.y);
        max_x = max_x.max(n.x + n.width);
        max_y = max_y.max(n.y + n.height);
    }
    for e in edges {
        for p in &e.points {
            min_x = min_x.min(p.x);
            min_y = min_y.min(p.y);
            max_x = max_x.max(p.x);
            max_y = max_y.max(p.y);
        }
        if let Some(l) = &e.label {
            min_x = min_x.min(l.x - l.width / 2.0);
            max_x = max_x.max(l.x + l.width / 2.0);
            min_y = min_y.min(l.y - l.height / 2.0);
            max_y = max_y.max(l.y + l.height / 2.0);
        }
    }

    if !min_x.is_finite() || !min_y.is_finite() || !max_x.is_finite() || !max_y.is_finite() {
        return None;
    }
    Some(Bounds {
        min_x,
        min_y,
        max_x,
        max_y,
    })
}

#[cfg(test)]
fn test_config(value: serde_json::Value) -> merman_model::presentation::PresentationConfig {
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
    use super::*;
    use merman_render_core::resources::RenderResourcePolicy;
    use merman_render_core::text::{DeterministicTextMeasurer, TextMetrics};
    use std::cell::Cell;

    #[test]
    fn requirement_single_row_retains_its_origin_without_replaying_host_requests() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct OriginRequests(AtomicUsize);
        impl TextMeasurer for OriginRequests {
            fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
                DeterministicTextMeasurer::default().measure(text, style)
            }

            fn measure_svg_create_text_bbox_y_offset_px(
                &self,
                _text: &str,
                _style: &TextStyle,
            ) -> f64 {
                self.0.fetch_add(1, Ordering::Relaxed);
                -7.25
            }
        }

        for trailing_empty_row in [false, true] {
            let measurer = OriginRequests(AtomicUsize::new(0));
            let mut lines = vec![vec![
                ("Alpha".to_owned(), MermaidMarkdownWordType::Normal),
                ("Beta".to_owned(), MermaidMarkdownWordType::Em),
            ]];
            if trailing_empty_row {
                lines.push(Vec::new());
            }
            let (metrics, origin) = measure_requirement_svg_word_lines(
                &measurer,
                &measurer,
                &lines,
                &TextStyle::default(),
            );
            assert_eq!(origin, -7.25);
            assert!(metrics.height > 0.0);
            assert_eq!(metrics.line_count, lines.len());
            assert_eq!(measurer.0.load(Ordering::Relaxed), 2);
        }
    }

    fn prepared_html_specs(lines: Vec<RequirementLabelSpec>) -> Vec<RequirementLabelSpec> {
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        prepare_requirement_label_specs(
            lines,
            true,
            &merman_model::MermaidConfig::from_value(serde_json::json!({})),
            &meter,
        )
        .expect("prepare Requirement test HTML")
    }

    #[cfg(feature = "layout-shoal")]
    #[test]
    fn narrower_html_rows_rewrap_from_the_authored_breaks() {
        let config = serde_json::json!({"htmlLabels": true});
        let styles =
            requirement_measurement_styles(&RequirementConfigView::new(&config).layout_settings());
        let measurer = DeterministicTextMeasurer::default();
        let typography = RequirementNodeTypography::default();
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        let row = || {
            prepared_html_specs(vec![node_label_spec(
                "g\u{200b}abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ".to_owned(),
                false,
                false,
                false,
            )])
            .pop()
            .unwrap()
        };
        let measure = |row: &mut RequirementLabelSpec, cap| {
            row.fit_wrap_width_px = Some(cap);
            measure_node_row(&measurer, &typography, &styles, row, Some(&meter))
                .unwrap()
                .unwrap()
        };
        let mut staged = row();
        let authored = staged.html.clone().unwrap();
        measure(&mut staged, 116);
        assert!(staged.unbroken_html.is_some());
        let wide = staged.html.clone().unwrap();
        let staged_metrics = measure(&mut staged, 77);
        let mut direct = row();
        let direct_metrics = measure(&mut direct, 77);
        let staged_html = staged.html.as_deref().unwrap().as_str();
        assert_ne!(staged_html, wide.as_str());
        assert_eq!(staged_html, direct.html.as_deref().unwrap().as_str());
        assert_eq!(
            staged.unbroken_html.as_deref().unwrap().as_str(),
            authored.as_str()
        );
        assert!(staged_html.contains("g\u{200b}"));
        assert_eq!(
            (staged_metrics.width, staged_metrics.height),
            (direct_metrics.width, direct_metrics.height)
        );
    }

    struct FamilySelectionMeasurer;

    impl TextMeasurer for FamilySelectionMeasurer {
        fn measure(&self, _text: &str, _style: &TextStyle) -> TextMetrics {
            TextMetrics {
                width: 0.0,
                height: 10.0,
                line_count: 1,
            }
        }

        fn measure_svg_simple_text_bbox_width_px(&self, _text: &str, style: &TextStyle) -> f64 {
            if style.font_family.as_deref() == Some("sans-serif") {
                200.0
            } else {
                100.0
            }
        }

        fn measure_svg_simple_text_bbox_height_px(&self, _text: &str, _style: &TextStyle) -> f64 {
            10.0
        }
    }

    #[derive(Default)]
    struct PhaseHeightMeasurer {
        inner: DeterministicTextMeasurer,
        render_phase: Cell<bool>,
    }

    impl TextMeasurer for PhaseHeightMeasurer {
        fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
            self.inner.measure(text, style)
        }

        fn measure_mermaid_calculate_text_dimensions(
            &self,
            text: &str,
            style: &TextStyle,
        ) -> TextMetrics {
            self.inner
                .measure_mermaid_calculate_text_dimensions(text, style)
        }

        fn measure_wrapped(
            &self,
            text: &str,
            style: &TextStyle,
            max_width: Option<f64>,
            wrap_mode: WrapMode,
        ) -> TextMetrics {
            let mut metrics = self
                .inner
                .measure_wrapped(text, style, max_width, wrap_mode);
            if self.render_phase.get() {
                metrics.height += 12.0;
            }
            metrics
        }
    }

    #[test]
    fn requirement_layout_work_counts_prototype_named_requirements_and_elements() {
        for (requirement_name, element_name) in
            [("__proto__", "constructor"), ("constructor", "__proto__")]
        {
            let mut model: RequirementDiagramModel = serde_json::from_value(serde_json::json!({
                "requirements": [{ "name": requirement_name, "type": "Requirement" }],
                "elements": [{ "name": element_name, "type": "System" }],
            }))
            .expect("valid Requirement model");
            assert_eq!(requirement_layout_work_units(&model), 2);
            model.relationships.push(
                merman_model::families::requirement::RequirementRelationship {
                    rel_type: "satisfies".to_string(),
                    src: element_name.to_string(),
                    dst: requirement_name.to_string(),
                },
            );
            assert_eq!(requirement_layout_work_units(&model), 5);
        }
    }

    #[test]
    fn requirement_source_font_weight_reaches_resolved_measurement_style() {
        let meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        for (declarations, expected) in [
            (vec!["fill:#f9f", " font-weight:bold"], "bold"),
            (vec!["font-weight: 700 !important"], "700"),
            (vec!["font-weight: normal", "stroke:blue"], "normal"),
        ] {
            let declarations = declarations
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>();
            let typography = RequirementNodeTypography::resolve(&declarations, &meter).unwrap();
            let style = typography.resolve_text_style(&TextStyle::default());
            assert_eq!(style.font_weight.as_deref(), Some(expected));
        }
    }

    #[test]
    fn requirement_calculate_text_width_uses_mermaid_dimension_selection() {
        let style = TextStyle {
            font_family: Some("configured".to_string()),
            font_size: 16.0,
            font_weight: None,
            font_style: None,
        };

        assert_eq!(
            calculate_text_width_like_mermaid_px(&FamilySelectionMeasurer, &style, "label"),
            100
        );
    }

    #[test]
    fn requirement_box_wraps_with_root_font_probe_before_group_bbox_padding() {
        let measurer = DeterministicTextMeasurer::default();
        let family = Some(merman_render_core::config::MERMAID_DEFAULT_FONT_FAMILY_CSS.to_string());
        let regular = TextStyle {
            font_family: family.clone(),
            font_size: 24.0,
            font_weight: None,
            font_style: None,
        };
        let bold = TextStyle {
            font_family: family.clone(),
            font_size: 24.0,
            font_weight: Some("bold".to_string()),
            font_style: None,
        };
        let calculation = TextStyle {
            font_family: family,
            font_size: 10.0,
            font_weight: None,
            font_style: None,
        };
        let styles = RequirementMeasurementStyles {
            node_wrap_mode: WrapMode::HtmlLike,
            edge_wrap_mode: WrapMode::HtmlLike,
            html_regular: regular.clone(),
            html_bold: bold,
            calculation: calculation.clone(),
        };
        let body = "Text: font size precedence should be deterministic";
        let lines = vec![
            node_label_spec(
                "&lt;&lt;Requirement&gt;&gt;".to_string(),
                false,
                false,
                true,
            ),
            node_label_spec("req_font_size".to_string(), true, true, true),
            node_label_spec("ID: req_font_size".to_string(), false, false, false),
            node_label_spec(body.to_string(), false, false, false),
            node_label_spec("Risk: Low".to_string(), false, false, false),
            node_label_spec("Verification: Test".to_string(), false, false, false),
        ];

        let text = measure_requirement_label_metrics(
            &measurer,
            &RequirementNodeTypography::default(),
            &styles,
            body,
            Some(&format!("<p>{body}</p>")),
            false,
            None,
        )
        .unwrap()
        .expect("text line should be measured");
        let layout = requirement_box_layout(
            &measurer,
            &RequirementNodeTypography::default(),
            &styles,
            prepared_html_specs(lines),
            20.0,
            20.0,
            None,
        )
        .unwrap();

        let expected_max_width =
            calculate_text_width_like_mermaid_px(&measurer, &calculation, body) + 50;
        assert_eq!(text.max_width_px, expected_max_width);
        assert_eq!(text.width, expected_max_width as f64);
        assert!(
            text.height > regular.font_size,
            "the constrained requirement body must wrap"
        );
        assert_eq!(layout.width, text.width + 20.0);
        assert!(layout.height > text.height + 20.0);
        assert_eq!(layout.lines.len(), 6);
        assert_eq!(layout.lines[0].y_offset, 0.0);
        assert_eq!(layout.lines[1].y_offset, layout.lines[0].metrics.height);
        assert_eq!(layout.divider_y_offset, Some(layout.lines[2].y_offset));
    }

    #[test]
    fn requirement_svg_final_faces_do_not_change_the_prior_wrapping_probe() {
        struct FaceSensitiveMeasurer;

        impl TextMeasurer for FaceSensitiveMeasurer {
            fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
                let size = if matches!(style.font_weight.as_deref(), Some("bold" | "700")) {
                    20.0
                } else {
                    10.0
                };
                TextMetrics {
                    width: text.chars().count() as f64 * size,
                    height: size,
                    line_count: 1,
                }
            }

            fn measure_svg_tspan_text_bbox_height_px(&self, text: &str, style: &TextStyle) -> f64 {
                assert!(
                    !text.contains('\n'),
                    "terminal bbox receives one retained word"
                );
                self.measure(text, style).height
            }

            fn measure_svg_create_text_bbox_y_offset_px(
                &self,
                text: &str,
                style: &TextStyle,
            ) -> f64 {
                if text.is_empty() {
                    return 0.0;
                }
                if matches!(style.font_weight.as_deref(), Some("bold" | "700")) {
                    -5.0
                } else {
                    -2.0
                }
            }

            fn measure_mermaid_calculate_text_dimensions(
                &self,
                _text: &str,
                style: &TextStyle,
            ) -> TextMetrics {
                assert_eq!(style.font_weight, None, "root/config probe stays regular");
                TextMetrics {
                    width: 10.0,
                    height: 10.0,
                    line_count: 1,
                }
            }

            fn measure_wrapped(
                &self,
                _text: &str,
                _style: &TextStyle,
                _max_width: Option<f64>,
                _wrap_mode: WrapMode,
            ) -> TextMetrics {
                panic!("SVG terminal rows must use computed length and literal tspan bounds")
            }
        }

        let config = serde_json::json!({"htmlLabels": false});
        let settings = RequirementConfigView::new(&config).layout_settings();
        let base = requirement_measurement_styles(&settings);
        let meter = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::default()));
        let row_step = base.html_regular.font_size * 1.1;
        for (declarations, bold, text, expected_width, expected_height) in [
            (vec![], false, "WW WW", 50.0, 10.0),
            (vec![], true, "WW WW", 100.0, 20.0),
            (
                vec!["font-weight:normal".to_owned()],
                true,
                "WW WW",
                50.0,
                10.0,
            ),
            (
                vec!["font-weight:700".to_owned()],
                false,
                "WW WW",
                100.0,
                20.0,
            ),
            (vec![], true, "W<br/>WW WW", 50.0, row_step + 13.0),
            (
                vec![],
                true,
                "W<br/>`x`<br/>WW WW",
                50.0,
                2.0 * row_step + 13.0,
            ),
            (vec![], true, "`x`<br/>WW WW", 50.0, 10.0),
            (vec![], true, "W<br/>`x`", 20.0, 20.0),
            (
                vec!["font-weight:700".to_owned()],
                false,
                "W<br/>WW WW",
                50.0,
                row_step + 13.0,
            ),
            (
                vec!["font-weight:normal".to_owned()],
                true,
                "W<br/>**WWW**",
                60.0,
                // Source normal applies only to row zero: [-2, 8]. The bold tail is [-5, 15].
                row_step + 15.0 - (-2.0),
            ),
        ] {
            let typography = RequirementNodeTypography::resolve(&declarations, &meter).unwrap();
            let styles = typography.apply_to(&base);
            let metrics = measure_requirement_label_metrics(
                &FaceSensitiveMeasurer,
                &typography,
                &styles,
                text,
                None,
                bold,
                None,
            )
            .unwrap();
            let metrics = metrics.unwrap();
            assert_eq!(metrics.max_width_px, 60);
            assert_eq!(metrics.width, expected_width, "{declarations:?}/{text}");
            assert!(
                (metrics.height - expected_height).abs() < 1e-9,
                "{declarations:?}/{text}: {} != {expected_height}",
                metrics.height
            );
        }
    }

    #[test]
    fn requirement_svg_literal_rows_union_each_word_face_at_its_retained_baseline() {
        struct LiteralWordMeasurer;

        impl TextMeasurer for LiteralWordMeasurer {
            fn measure(&self, _text: &str, _style: &TextStyle) -> TextMetrics {
                panic!("literal SVG words must reach their dedicated operations")
            }

            fn measure_svg_text_computed_length_px(&self, text: &str, _style: &TextStyle) -> f64 {
                text.chars().count() as f64
            }

            fn measure_svg_tspan_text_bbox_height_px(&self, _text: &str, style: &TextStyle) -> f64 {
                if style.font_style.as_deref() == Some("italic") {
                    18.0
                } else {
                    10.0
                }
            }

            fn measure_svg_create_text_bbox_y_offset_px(
                &self,
                _text: &str,
                style: &TextStyle,
            ) -> f64 {
                if style.font_style.as_deref() == Some("italic") {
                    -30.0
                } else {
                    -2.0
                }
            }
        }

        let normal = MermaidMarkdownWordType::Normal;
        let italic = MermaidMarkdownWordType::Em;
        let style = TextStyle {
            font_size: 10.0,
            ..TextStyle::default()
        };
        for (lines, expected_width, expected_height) in [
            (vec![], 0.0, 0.0),
            (vec![vec![], vec![]], 0.0, 0.0),
            (vec![vec![("head", normal)], vec![]], 4.0, 10.0),
            (vec![vec![], vec![("tail", normal)]], 4.0, 10.0),
            (
                vec![vec![("A&lt;br&gt;B", normal), ("A\nB", italic)]],
                10.0,
                38.0,
            ),
            (
                vec![
                    vec![("head", normal)],
                    vec![("tail", normal)],
                    vec![("high", italic)],
                ],
                4.0,
                27.0,
            ),
            (
                vec![
                    vec![("head", normal)],
                    vec![],
                    vec![("tail", normal)],
                    vec![],
                    vec![("high", italic)],
                ],
                4.0,
                34.0,
            ),
        ] {
            let lines = lines
                .into_iter()
                .map(|row| {
                    row.into_iter()
                        .map(|(text, face)| (text.to_owned(), face))
                        .collect()
                })
                .collect::<Vec<_>>();
            let (metrics, _) = measure_requirement_svg_word_lines(
                &LiteralWordMeasurer,
                &LiteralWordMeasurer,
                &lines,
                &style,
            );
            assert_eq!(metrics.width, expected_width, "{lines:?}");
            assert_eq!(metrics.height, expected_height, "{lines:?}");
            let expected_rows = if lines.iter().all(Vec::is_empty) {
                0
            } else {
                lines.len()
            };
            assert_eq!(metrics.line_count, expected_rows, "{lines:?}");
        }
    }

    #[test]
    fn prepared_html_plain_width_keeps_create_text_quantization_and_host_height() {
        struct FractionalMetrics;
        impl TextMeasurer for FractionalMetrics {
            fn measure(&self, _text: &str, _style: &TextStyle) -> TextMetrics {
                TextMetrics {
                    width: 14.4,
                    height: 31.12345,
                    line_count: 1,
                }
            }
        }
        let config = serde_json::json!({"htmlLabels": true});
        let styles =
            requirement_measurement_styles(&RequirementConfigView::new(&config).layout_settings());
        let metrics = measure_requirement_label_metrics(
            &FractionalMetrics,
            &RequirementNodeTypography::default(),
            &styles,
            "plain",
            Some("<p>plain</p>"),
            false,
            None,
        )
        .unwrap();
        let metrics = metrics.unwrap();
        assert_eq!(metrics.width, 14.40625);
        assert_eq!(metrics.height, 31.12345);
    }

    #[test]
    fn opaque_render_measurements_rebuild_node_stacking_offsets() {
        let measurer = PhaseHeightMeasurer::default();
        let styles = RequirementMeasurementStyles {
            node_wrap_mode: WrapMode::HtmlLike,
            edge_wrap_mode: WrapMode::HtmlLike,
            html_regular: TextStyle::default(),
            html_bold: TextStyle {
                font_weight: Some("bold".to_string()),
                ..TextStyle::default()
            },
            calculation: TextStyle::default(),
        };
        let prepared = requirement_box_layout(
            &measurer,
            &RequirementNodeTypography::default(),
            &styles,
            prepared_html_specs(vec![
                node_label_spec(
                    "&lt;&lt;Requirement&gt;&gt;".to_string(),
                    false,
                    false,
                    true,
                ),
                node_label_spec("requirement-a".to_string(), true, true, true),
                node_label_spec("ID: REQ-1".to_string(), false, false, false),
            ]),
            20.0,
            20.0,
            None,
        )
        .unwrap()
        .into_node_plan()
        .2;
        let prepared_body_offset = prepared.lines[2].y_offset;

        measurer.render_phase.set(true);
        let measurements = RequirementRenderLabelMeasurements {
            measurer: &measurer,
            styles: Some(styles),
            reuse_prepared: false,
        };
        let rendered = measurements
            .node_plan_for_render(&prepared)
            .expect("opaque labels remain measurable");

        assert!(matches!(rendered, Cow::Owned(_)));
        for (prepared, rendered) in prepared.lines.iter().zip(&rendered.lines) {
            assert!(Arc::ptr_eq(
                prepared.html.as_ref().expect("prepared HTML"),
                rendered.html.as_ref().expect("replayed HTML"),
            ));
        }
        assert!(rendered.lines[1].metrics.height > prepared.lines[1].metrics.height);
        assert_eq!(rendered.lines[1].y_offset, rendered.lines[0].metrics.height);
        assert_eq!(
            rendered.lines[2].y_offset,
            rendered.lines[0].metrics.height + rendered.lines[1].metrics.height + 20.0
        );
        assert_ne!(rendered.lines[2].y_offset, prepared_body_offset);
        assert_eq!(
            rendered.divider_y_offset,
            Some(rendered.lines[0].metrics.height + rendered.lines[1].metrics.height + 20.0)
        );
    }

    #[test]
    fn opaque_requirement_measurements_replay_the_fit_width_cap() {
        let measurer = PhaseHeightMeasurer::default();
        for html in [true, false] {
            let config = merman_model::MermaidConfig::from_value(serde_json::json!({
                "htmlLabels": html,
            }));
            let settings = RequirementConfigView::new(config.as_value()).layout_settings();
            let styles = requirement_measurement_styles(&settings);
            let meter = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::default()));
            let row = RequirementLabelSpec {
                fit_wrap_width_px: Some(120),
                ..node_label_spec(
                    "Text: Require durable proof before all access is granted".to_owned(),
                    false,
                    false,
                    false,
                )
            };
            let specs = prepare_requirement_label_specs(vec![row], html, &config, &meter).unwrap();
            measurer.render_phase.set(false);
            let (_, _, prepared) = requirement_box_layout(
                &measurer,
                &RequirementNodeTypography::default(),
                &styles,
                specs,
                20.0,
                REQUIREMENT_BOX_PADDING,
                Some(&meter),
            )
            .unwrap()
            .into_node_plan();
            measurer.render_phase.set(true);
            let measurements = RequirementRenderLabelMeasurements {
                measurer: &measurer,
                styles: Some(styles),
                reuse_prepared: false,
            };
            let replayed = measurements.node_plan_for_render(&prepared).unwrap();
            assert!(matches!(replayed, Cow::Owned(_)));
            for plan in [&prepared, replayed.as_ref()] {
                let metrics = plan.lines[0].metrics;
                assert_eq!(metrics.max_width_px, 120, "html={html}");
                assert!(metrics.fit_wrapped, "html={html}");
            }
        }
    }

    #[test]
    fn requirement_svg_node_and_edge_padding_have_separate_owners() {
        let measurer = PhaseHeightMeasurer::default();
        let config = serde_json::json!({"htmlLabels": false});
        let settings = RequirementConfigView::new(&config).layout_settings();
        let styles = requirement_measurement_styles(&settings);
        let raw = measure_requirement_label_metrics(
            &measurer,
            &RequirementNodeTypography::default(),
            &styles,
            "line",
            None,
            false,
            None,
        )
        .unwrap();
        let layout = requirement_box_layout(
            &measurer,
            &RequirementNodeTypography::default(),
            &styles,
            vec![node_label_spec("line".to_owned(), false, false, true)],
            20.0,
            20.0,
            None,
        )
        .unwrap();
        let raw = raw.unwrap();
        assert_eq!(layout.lines[0].metrics.height, raw.height + 6.0);
        assert_eq!(layout.height, raw.height + 6.0 + 20.0);
        let edge = measure_requirement_edge_label_metrics(&measurer, &styles, "line").unwrap();
        assert_eq!(edge.height, raw.height + 4.0);
        assert_eq!(edge.width, raw.width + 4.0);
        assert_eq!(edge.max_width_px, 200);
        let prepared = layout.into_node_plan().2;
        let measurements = RequirementRenderLabelMeasurements {
            measurer: &measurer,
            styles: Some(styles),
            reuse_prepared: false,
        };
        let rendered = measurements.node_plan_for_render(&prepared).unwrap();
        assert_eq!(rendered.lines[0].metrics.height, raw.height + 6.0);
    }

    #[test]
    fn requirement_rejects_oversized_host_text_dimensions() {
        use merman_render_core::text::measurement::TextMeasurementPhase;

        let model: RequirementDiagramModel = serde_json::from_value(serde_json::json!({
            "direction": "TB",
            "requirements": [{"name": "demo", "type": "Requirement", "text": "A requirement"}],
        }))
        .unwrap();
        let session = crate::test_support::oversized_text_dimensions_session();
        for html_labels in [true, false] {
            let config = merman_model::MermaidConfig::from_value(
                serde_json::json!({"htmlLabels": html_labels}),
            );
            let settings = RequirementConfigView::new(config.as_value()).layout_settings();
            let meter = Arc::new(OperationWorkMeter::new(
                RenderResourcePolicy::unbounded_for_trusted_input(),
            ));
            let measurer = session.routed(&meter, TextMeasurementPhase::Layout, None);
            let result = measure_requirement(&model, &config, &measurer, &settings, &meter);
            let error = result.err().expect("oversized host measurement must fail");
            assert!(
                matches!(&error, Error::InvalidModel { message } if message.contains("text dimension")),
                "{error:?}"
            );
        }
    }

    #[test]
    fn requirement_prepared_binding_includes_node_and_edge_label_modes() {
        use merman_render_core::text::measurement::{
            TextMeasurementPhase, TextMeasurementPolicy, TextMeasurementSession,
        };
        let session = TextMeasurementSession::new(TextMeasurementPolicy::deterministic());
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let measurer = session.routed(&meter, TextMeasurementPhase::Layout, None);
        let html_config = serde_json::json!({});
        let svg_config = serde_json::json!({"htmlLabels": false});
        let html = RequirementConfigView::new(&html_config).layout_settings();
        let svg = RequirementConfigView::new(&svg_config).layout_settings();
        let html_binding =
            RequirementLabelMeasurementBinding::for_measurer(&html, &measurer).unwrap();
        let svg_binding =
            RequirementLabelMeasurementBinding::for_measurer(&svg, &measurer).unwrap();
        assert!(html_binding.matches(&html, &measurer));
        assert!(svg_binding.matches(&svg, &measurer));
        assert!(!html_binding.matches(&svg, &measurer));
        assert!(!svg_binding.matches(&html, &measurer));
        let edge_config = serde_json::json!({"flowchart": {"htmlLabels": false}});
        let mixed = RequirementConfigView::new(&edge_config).layout_settings();
        assert!(!html_binding.matches(&mixed, &measurer));
    }
}
