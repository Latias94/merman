//! Usecase label preparation, graph placement, and complete Mermaid-compatible SVG.

use merman_model::{
    families::usecase::{UsecaseDiagramModel, UsecaseLabelType},
    presentation::PresentationConfig,
};
use merman_render_core::{
    Bounds, LayoutEdge, LayoutLabel, LayoutNode, LayoutPoint, Result,
    layout_work::OperationLayoutWorkControl,
    math::{MathRenderer, PreparedMathEvidenceLease},
    resources::{OperationWorkMeter, PreparedTextRetainedReservation},
    text::{TextMeasurer, TextMetrics, TextStyle},
};
use merman_theme_contract::v2::{Color, FamilyTheme};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashMap, sync::Arc};

pub mod actor;
#[cfg(feature = "layout-dagre")]
mod dagre;
#[cfg(feature = "layout-elk")]
mod elk;
#[cfg(feature = "layout-grid")]
mod grid;
#[cfg(feature = "layout-layered")]
mod layered;
#[cfg(any(
    feature = "layout-dagre",
    feature = "layout-elk",
    feature = "layout-grid",
    feature = "layout-layered",
    feature = "layout-shoal"
))]
pub mod layout;
mod marker;
mod measure;
#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
mod parity_routes;
mod preparation;
mod source_style;
mod svg;
mod theme;

#[cfg(feature = "layout-shoal")]
pub use marker::UsecaseMarker;
#[cfg(any(feature = "layout-elk", feature = "layout-shoal"))]
pub use measure::spacing as configured_usecase_spacing;
pub use preparation::UsecasePreparation;
#[cfg(feature = "layout-shoal")]
pub use svg::{UsecaseCanonicalSvg, UsecaseEdgePainter, UsecasePaintedEdge};
#[cfg(feature = "native-compact")]
pub use svg::{UsecaseCompactRequest, with_native_compact_scene};
pub use svg::{UsecaseSvgContext, render_usecase_diagram_svg_model};
use theme::UsecaseCssBinding;

/// Mermaid's nonMarkdownToHTML/nonMarkdownToLines treat a literal \n as a line break.
/// Keep the source label intact for accessibility while sharing its rendered text with measurement.
pub(crate) fn normalize_plain_label_line_breaks(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains("\\n") {
        std::borrow::Cow::Owned(text.replace("\\n", "\n"))
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsecaseDiagramLayout {
    pub nodes: Vec<LayoutNode>,
    pub edges: Vec<LayoutEdge>,
    pub bounds: Option<Bounds>,
}

#[derive(Debug, Clone)]
pub struct UsecaseLabelPlan {
    pub text: String,
    pub(crate) label_type: UsecaseLabelType,
    /// Text bbox before the SVG edge background or node minimum-width box is applied.
    pub(crate) text_metrics: TextMetrics,
    pub metrics: TextMetrics,
    pub(crate) style: TextStyle,
    pub(crate) max_width: Option<f64>,
    pub(crate) styles: indexmap::IndexMap<String, String>,
    /// Final HTML terminal shared by measurement and emission, including effective Markdown config.
    pub(crate) html: Option<Arc<measure::UsecasePreparedHtmlLabel>>,
    #[cfg(feature = "layout-layered")]
    pub(crate) layered_svg: Option<Arc<measure::UsecasePreparedSvgLabel>>,
}

pub fn package_tab_size(label: &UsecaseLabelPlan) -> (f64, f64) {
    const MIN_WIDTH: f64 = 80.0;
    const PADDING_X: f64 = 10.0;
    const PADDING_Y: f64 = 5.0;
    (
        MIN_WIDTH.max(label.metrics.width + 2.0 * PADDING_X),
        label.metrics.height + 2.0 * PADDING_Y,
    )
}

/// Left edge, width and height of the drawn tab measured from the boundary's top.
pub fn package_tab_geometry(
    left: f64,
    top: f64,
    width: f64,
    label: &UsecaseLabelPlan,
    placed_title: Option<&LayoutLabel>,
) -> (f64, f64, f64) {
    let (tab_width, tab_height) = package_tab_size(label);
    let tab_width = width.min(placed_title.map_or(tab_width, |title| title.width));
    let x = placed_title.map_or(left, |title| {
        (title.x - tab_width / 2.0).clamp(left, (left + width - tab_width).max(left))
    });
    let height = placed_title.map_or(tab_height, |title| title.y - top + title.height / 2.0);
    (x, tab_width, height)
}

#[derive(Debug, Clone)]
pub(crate) struct UsecaseJsonRowPlan {
    pub key: UsecaseLabelPlan,
    pub value: UsecaseLabelPlan,
    pub accessible_key: String,
    pub height: f64,
}

#[derive(Debug, Clone)]
pub(crate) struct UsecaseJsonTablePlan {
    pub rows: Vec<UsecaseJsonRowPlan>,
    pub key_width: f64,
    pub value_width: f64,
    pub title_height: f64,
    pub border_width: f64,
}

#[derive(Debug, Clone)]
pub struct UsecaseNodePlan {
    pub id: String,
    pub(crate) source_style: String,
    _source_style_retained: Option<Arc<PreparedTextRetainedReservation>>,
    #[cfg(feature = "layout-shoal")]
    stroke_width: f64,
    pub parent: Option<String>,
    pub(crate) source_label: String,
    pub label: UsecaseLabelPlan,
    pub stereotype: Option<UsecaseLabelPlan>,
    pub(crate) folded_stereotype: bool,
    pub width: f64,
    pub height: f64,
    pub is_boundary: bool,
    pub package: bool,
    pub ellipse: bool,
    #[cfg(feature = "layout-layered")]
    pub(crate) layered_ellipse: Option<kurbo::Size>,
    pub(crate) table: Option<UsecaseJsonTablePlan>,
    pub(crate) dagre_helper: bool,
}

impl UsecaseNodePlan {
    #[doc(hidden)]
    #[cfg(feature = "layout-shoal")]
    pub fn stroke_outset(&self) -> f64 {
        self.stroke_width / 2.0
    }
}

#[doc(hidden)]
pub fn usecase_diagram_padding(
    config: &(impl merman_render_core::config::ConfigLookup + ?Sized),
) -> f64 {
    merman_render_core::config::config_f64(config, &["usecase", "diagramPadding"])
        .unwrap_or(20.0)
        .max(0.0)
}

#[derive(Debug, Clone)]
pub struct UsecaseEdgePlan {
    pub id: String,
    pub source_style: String,
    _source_style_retained: Option<Arc<PreparedTextRetainedReservation>>,
    /// Effective stroke width in diagram units, shared by the shaft and its markers.
    stroke_width: f64,
    solid_marker_stem: bool,
    #[cfg(feature = "layout-layered")]
    pub(crate) layered_marker_stroke: Option<String>,
    pub animated: bool,
    pub(crate) original_id: Option<String>,
    pub(crate) self_loop_node: Option<String>,
    pub(crate) dagre_recursive: bool,
    pub source: String,
    pub target: String,
    pub label: Option<UsecaseLabelPlan>,
    pub minlen: usize,
    pub start_marker: Option<String>,
    pub end_marker: Option<String>,
    pub(crate) dotted: bool,
    pub(crate) internal: bool,
}

impl UsecaseEdgePlan {
    /// Effective stroke width in diagram units.
    pub fn stroke_width(&self) -> f64 {
        self.stroke_width
    }

    fn marker_name(&self, start: bool) -> Option<&str> {
        if start {
            self.start_marker.as_deref()
        } else {
            self.end_marker.as_deref()
        }
    }

    pub fn dagre_self_loop_endpoint(&self) -> Option<&str> {
        self.self_loop_node
            .as_deref()
            .filter(|_| !self.dagre_recursive)
    }
}

/// The prepared styles, labels and graph inputs shared by layout and emission.
#[derive(Debug)]
pub struct UsecaseMeasured {
    css: UsecaseCssBinding,
    pub nodes: Vec<UsecaseNodePlan>,
    pub edges: Vec<UsecaseEdgePlan>,
}

#[cfg(feature = "layout-shoal")]
impl UsecaseMeasured {
    pub fn canonical_route_style(
        &self,
        config: &Value,
    ) -> merman_render_core::route_paint::RouteStyle {
        let curve = self.css.native_curve().unwrap_or_else(|| {
            config
                .pointer("/flowchart/curve")
                .and_then(Value::as_str)
                .unwrap_or("basis")
        });
        let radius = config
            .pointer("/flowchart/roundedCornerRadius")
            .and_then(Value::as_f64)
            .filter(|radius| radius.is_finite() && *radius >= 0.0)
            .unwrap_or(8.0);
        merman_render_core::route_paint::RouteStyle::from_interpolate(curve, radius)
    }

    pub fn marker_for_edge(&self, plan: &UsecaseEdgePlan, start: bool) -> Option<UsecaseMarker> {
        UsecaseMarker::for_edge(plan, start, self.css.look == "neo", self.css.marker_style)
    }

    pub fn connector_width(&self) -> f64 {
        self.css.connector_width
    }
}

/// Measured Usecase inputs paired with the backend's accepted geometry.
#[derive(Debug)]
pub struct UsecasePrepared {
    measured: UsecaseMeasured,
    layout: UsecaseDiagramLayout,
    edge_paths: HashMap<String, Vec<LayoutPoint>>,
    elk: bool,
    #[cfg(feature = "layout-grid")]
    grid: Option<grid::UsecaseGridPaint>,
    #[cfg(feature = "layout-layered")]
    layered: Option<layered::Paint>,
}

impl UsecasePrepared {
    #[cfg(any(
        feature = "layout-dagre",
        feature = "layout-elk",
        feature = "layout-grid",
        feature = "layout-layered",
        feature = "layout-shoal"
    ))]
    fn new(
        measured: UsecaseMeasured,
        layout: UsecaseDiagramLayout,
        edge_paths: HashMap<String, Vec<LayoutPoint>>,
        elk: bool,
    ) -> Self {
        Self {
            measured,
            layout,
            edge_paths,
            elk,
            #[cfg(feature = "layout-grid")]
            grid: None,
            #[cfg(feature = "layout-layered")]
            layered: None,
        }
    }

    pub fn layout(&self) -> &UsecaseDiagramLayout {
        &self.layout
    }

    #[doc(hidden)]
    pub fn prepared_math_evidence(
        &self,
        work: &Arc<OperationWorkMeter>,
    ) -> Result<PreparedMathEvidenceLease> {
        use std::collections::{BTreeMap, HashSet};

        let mut occurrences = BTreeMap::new();
        let mut register = |formula: &Arc<merman_render_core::math::PreparedMathLabel>| {
            if let Some(expectation) = formula.expectation(1) {
                let (_, count) = occurrences
                    .entry(expectation.occurrence_id().clone())
                    .or_insert_with(|| (Arc::clone(formula), 0usize));
                *count += 1;
            }
        };
        let mut register_plan = |label: &UsecaseLabelPlan| {
            if let Some(formula) = label.html.as_ref().and_then(|label| label.formula()) {
                register(formula);
            }
        };
        work.charge(self.measured.nodes.len())?;
        for node in self.measured.nodes.iter().filter(|node| !node.dagre_helper) {
            register_plan(&node.label);
            if let Some(stereotype) = &node.stereotype {
                register_plan(stereotype);
            }
            if let Some(table) = &node.table {
                work.charge(table.rows.len())?;
                for row in &table.rows {
                    register_plan(&row.key);
                    register_plan(&row.value);
                }
            }
        }
        work.charge(self.measured.edges.len())?;
        let mut edge_formulas = self
            .measured
            .edges
            .iter()
            .filter_map(|edge| {
                let label = edge.label.as_ref()?;
                label.html.as_deref()?.formula()?;
                Some((&edge.id, label))
            })
            .peekable();
        if edge_formulas.peek().is_some() {
            work.charge(self.layout.edges.len())?;
            let visible_edges: HashSet<_> = self
                .layout
                .edges
                .iter()
                .filter(|edge| edge.label.is_some())
                .map(|edge| edge.id.as_str())
                .collect();
            for (id, label) in edge_formulas {
                if visible_edges.contains(id.as_str()) {
                    register_plan(label);
                }
            }
        }
        #[cfg(feature = "layout-grid")]
        if let Some(grid) = &self.grid {
            work.charge(grid.labels.len())?;
            for formula in grid.labels.iter().filter_map(grid::GridLabel::formula) {
                register(formula);
            }
        }
        if occurrences.is_empty() {
            return Ok(PreparedMathEvidenceLease::default());
        }
        let mut entries = Vec::with_capacity(occurrences.len());
        let mut bytes = 0usize;
        for (_, (formula, count)) in occurrences {
            work.charge(1)?;
            if let Some(expectation) = formula.expectation(count) {
                let projection = formula.native_projection();
                bytes = bytes
                    .checked_add(PreparedMathEvidenceLease::retained_entry_bytes(
                        &expectation,
                        projection.map(Arc::as_ref),
                    ))
                    .ok_or_else(|| work.arithmetic_overflow())?;
                entries.push((expectation, projection.cloned()));
            }
        }
        let retained = work.reserve_prepared_text_retained_bytes(bytes)?;
        Ok(PreparedMathEvidenceLease::with_native_projections(
            entries,
            vec![retained],
        ))
    }

    #[cfg(all(feature = "layout-layered", feature = "layout-dagre"))]
    fn mark_layered_dagre_fallback(&mut self) {
        self.layered = Some(layered::Paint::DagreFallback);
    }

    #[cfg(feature = "layout-shoal")]
    pub fn measured(&self) -> &UsecaseMeasured {
        &self.measured
    }

    #[cfg(feature = "layout-shoal")]
    pub fn rough_edge_seed(&self) -> Option<f64> {
        let css = &self.measured.css;
        (css.look == "handDrawn" || css.sketches_edges()).then_some(css.hand_drawn_seed)
    }

    fn edge_points(&self, edge: &LayoutEdge) -> Vec<LayoutPoint> {
        self.edge_paths
            .get(&edge.id)
            .cloned()
            .unwrap_or_else(|| edge.points.clone())
    }
}

fn prepare_usecase_measurements(
    model: &UsecaseDiagramModel,
    config: &PresentationConfig,
    css: UsecaseCssBinding,
    measurer: &dyn TextMeasurer,
    math_renderer: Option<&(dyn MathRenderer + Send + Sync)>,
    work: &mut OperationLayoutWorkControl,
) -> Result<UsecaseMeasured> {
    let (nodes, edges) = measure::measure(
        model,
        config,
        &css,
        measurer,
        math_renderer,
        work,
        #[cfg(feature = "layout-grid")]
        None,
    )?;
    Ok(UsecaseMeasured { css, nodes, edges })
}

fn resolve_css(
    config: &PresentationConfig,
    native: Option<&FamilyTheme>,
    canvas: Option<Color>,
) -> UsecaseCssBinding {
    let mut css = UsecaseCssBinding::new(config);
    css.canvas_background = canvas;
    if let Some(theme) = native {
        css.apply_native(config, theme, canvas);
    }
    css
}

#[cfg(feature = "layout-dagre")]
fn layout_dagre(
    model: &UsecaseDiagramModel,
    config: &(impl merman_render_core::config::ConfigLookup + ?Sized),
    measured: &mut UsecaseMeasured,
    work: &mut OperationLayoutWorkControl,
) -> Result<UsecaseDiagramLayout> {
    dagre::expand_self_loops(
        &mut measured.nodes,
        &mut measured.edges,
        &measured.css.generic_font,
        work,
    )?;
    dagre::layout(model, config, &measured.nodes, &mut measured.edges, work)
}

#[cfg(feature = "layout-dagre")]
fn prepare_dagre(
    model: &UsecaseDiagramModel,
    config: &(impl merman_render_core::config::ConfigLookup + ?Sized),
    mut measured: UsecaseMeasured,
    work: &mut OperationLayoutWorkControl,
) -> Result<UsecasePrepared> {
    let mut layout = layout_dagre(model, config, &mut measured, work)?;
    let edge_paths = parity_routes::prepare_edge_paths(
        &mut layout,
        &measured.nodes,
        &measured.edges,
        config,
        false,
        work,
    )?;
    Ok(UsecasePrepared::new(measured, layout, edge_paths, false))
}

/// The literal source Mermaid passes to createText, before selecting its math branch.
pub(crate) fn create_text_source(text: &str, kind: UsecaseLabelType) -> std::borrow::Cow<'_, str> {
    match kind {
        UsecaseLabelType::Markdown => std::borrow::Cow::Borrowed(text),
        UsecaseLabelType::Text => std::borrow::Cow::Owned(
            normalize_plain_label_line_breaks(text)
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;"),
        ),
    }
}

fn shoal_html_labels(config: &PresentationConfig) -> bool {
    cfg!(feature = "layout-shoal")
        && config.get_str("layout") == Some("shoal")
        && config.get_bool("htmlLabels") != Some(false)
}

fn label_source(
    text: &str,
    kind: UsecaseLabelType,
    authored_html: bool,
) -> std::borrow::Cow<'_, str> {
    if authored_html && kind == UsecaseLabelType::Text {
        std::borrow::Cow::Borrowed(text)
    } else {
        create_text_source(text, kind)
    }
}

/// Reserializes admitted HTML as XHTML without interpreting entity-authored tags as markup.
fn html_text_label_fragment(
    sanitized: &str,
    charge: &mut impl FnMut(usize) -> Result<()>,
) -> Result<String> {
    charge(sanitized.len().max(1))?;
    let paragraph = format!("<p>{sanitized}</p>");
    charge(paragraph.len())?;
    if let Some(xhtml) = merman_markup::sanitize::html_fragment_to_xhtml(&paragraph) {
        charge(xhtml.len().max(1))?;
        if let Some(fragment) = xhtml_text_line_breaks(xhtml) {
            return Ok(fragment);
        }
    }

    let mut fallback = String::from("<p>");
    write_html_text_lines(&mut fallback, sanitized);
    fallback.push_str("</p>");
    Ok(fallback)
}

fn xhtml_text_line_breaks(xhtml: String) -> Option<String> {
    merman_render_core::svg_xml::prepared_fragment::rewrite_xhtml_text_line_breaks(
        xhtml,
        write_html_text_lines,
    )
}

fn write_html_text_lines(out: &mut String, text: &str) {
    let normalized;
    let text = if text.contains('\r') {
        normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        &normalized
    } else {
        text
    };
    for (index, line) in normalize_plain_label_line_breaks(text)
        .split('\n')
        .enumerate()
    {
        if index > 0 {
            out.push_str("<br/>");
        }
        merman_render_core::xml::escape_xml_serialized_text_into(out, line);
    }
}

fn accessible_html_text(
    sanitized: &str,
    mut charge: impl FnMut(usize) -> Result<()>,
) -> Result<String> {
    charge(sanitized.len().max(1))?;
    if !sanitized.contains(['<', '&', '\n', '\r']) && !sanitized.contains("\\n") {
        return Ok(sanitized.to_owned());
    }
    let fragment = html_text_label_fragment(sanitized, &mut charge)?;
    charge(fragment.len().max(1))?;
    let lines = merman_render_core::text::line_break::mermaid_html_breaks_to_newlines(&fragment);
    Ok(
        merman_render_core::text::mermaid_xhtml_label_text_content(&lines)
            .unwrap_or_else(|| sanitized.to_owned())
            .replace('\n', " "),
    )
}

fn sanitize_source_label(
    text: &str,
    kind: UsecaseLabelType,
    config: &PresentationConfig,
) -> String {
    let text = merman_markup::sanitize::sanitize_text(text, config.as_config());
    if cfg!(feature = "layout-shoal")
        && config.get_str("layout") == Some("shoal")
        && kind == UsecaseLabelType::Text
        && !shoal_html_labels(config)
        && let std::borrow::Cow::Owned(decoded) =
            merman_render_core::entities::decode_svg_text_content_entities(&text)
    {
        return decoded;
    }
    text
}

pub fn requires_math(
    model: &UsecaseDiagramModel,
    config: &merman_model::presentation::PresentationConfig,
) -> bool {
    if config.get_bool("htmlLabels") == Some(false) {
        return false;
    }
    let has_math = |text: &str, kind, authored_html| {
        let sanitized = merman_markup::sanitize::sanitize_text(text, config.as_config());
        merman_render_core::math::contains_delimited_math(&label_source(
            &sanitized,
            kind,
            authored_html,
        ))
    };
    let mut labels = model
        .nodes
        .iter()
        .flat_map(|node| {
            std::iter::once((node.label.as_str(), node.label_type)).chain(
                node.stereotype
                    .as_deref()
                    .map(|text| (text, UsecaseLabelType::Text)),
            )
        })
        .chain(
            model
                .boundaries
                .iter()
                .map(|boundary| (boundary.label.as_str(), boundary.label_type)),
        )
        .chain(
            model
                .notes
                .iter()
                .map(|note| (note.label.as_str(), note.label_type)),
        )
        .chain(model.relationships.iter().filter_map(|edge| {
            edge.label
                .as_deref()
                .map(|text| (text, edge.label_type.unwrap_or_default()))
        }));
    let authored_html = shoal_html_labels(config);
    if labels.any(|(text, kind)| has_math(text, kind, authored_html)) {
        return true;
    }
    // JSON cells show the complete leaf path, not each object key in isolation.
    let mut pending: Vec<_> = model
        .json_nodes
        .iter()
        .map(|node| (node, &node.value, String::new()))
        .collect();
    let literal_has_math = |text: &str| has_math(text, UsecaseLabelType::Text, false);
    while let Some((node, value, path)) = pending.pop() {
        let display_has_math = |text: &str| {
            node.display_string(text)
                .is_ok_and(|text| literal_has_math(&text))
        };
        match value {
            Value::Array(values)
                if !values.is_empty()
                    && values
                        .iter()
                        .all(|value| !value.is_array() && !value.is_object()) =>
            {
                if literal_has_math(&path)
                    || values
                        .iter()
                        .filter_map(Value::as_str)
                        .any(display_has_math)
                {
                    return true;
                }
            }
            Value::Array(values) if !values.is_empty() => {
                pending.extend(
                    values
                        .iter()
                        .enumerate()
                        .map(|(index, value)| (node, value, format!("{path}[{index}]"))),
                );
            }
            Value::Object(values) if !values.is_empty() => {
                pending.extend(values.iter().filter_map(|(key, value)| {
                    let key = node.display_string(key).ok()?;
                    let path = if path.is_empty() {
                        key.into_owned()
                    } else {
                        format!("{path}.{key}")
                    };
                    Some((node, value, path))
                }));
            }
            _ => {
                if literal_has_math(&path) || value.as_str().is_some_and(display_has_math) {
                    return true;
                }
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_label_breaks_only_xhtml_text_nodes() {
        let config = crate::test_support::presentation_config(serde_json::json!({
            "htmlLabels": true,
            "securityLevel": "strict"
        }));
        let source = concat!(
            "<span style='color:red;\\nfont-weight:bold'>Hi\\n&lt;b&gt;\nAgain</span>",
            "<a title='a\nb'>Info</a>",
            "<svg><text>svg\\ntext\nstays</text></svg>",
            "<strong>Last&#10;line</strong>"
        );
        let sanitized = merman_markup::sanitize::sanitize_text(source, config.as_config());
        let paragraph = format!("<p>{sanitized}</p>");
        let xhtml = merman_markup::sanitize::html_fragment_to_xhtml(&paragraph).unwrap();
        let mut charges = Vec::new();
        let fragment = html_text_label_fragment(&sanitized, &mut |amount| {
            charges.push(amount);
            Ok(())
        })
        .unwrap();
        assert_eq!(
            charges,
            [sanitized.len().max(1), paragraph.len(), xhtml.len().max(1)]
        );
        let doc = roxmltree::Document::parse(&fragment).unwrap();
        let element = |name| {
            doc.descendants()
                .find(|node| node.has_tag_name(name))
                .unwrap()
        };
        let span = element("span");
        assert_eq!(
            span.attribute("style"),
            Some("color:red;\\nfont-weight:bold")
        );
        assert_eq!(element("a").attribute("title"), Some("a\nb"));
        assert_eq!(span.children().filter(|n| n.has_tag_name("br")).count(), 2);
        assert!(
            span.children()
                .any(|n| n.is_text() && n.text() == Some("<b>"))
        );
        let svg = element("svg");
        assert_eq!(
            svg.tag_name().namespace(),
            Some("http://www.w3.org/2000/svg")
        );
        assert!(!svg.descendants().any(|node| node.has_tag_name("br")));
        assert_eq!(element("text").text(), Some("svg\\ntext\nstays"));
        assert_eq!(
            element("strong")
                .children()
                .filter(|n| n.has_tag_name("br"))
                .count(),
            1
        );
        assert_eq!(
            accessible_html_text("first\\n<strong>second</strong>", |_| Ok(())).unwrap(),
            "first second"
        );
    }

    #[test]
    fn xhtml_label_breaks_preserve_native_text_elements() {
        for tag in [
            "textarea", "title", "option", "style", "script", "xmp", "iframe", "noscript",
        ] {
            let native = format!("<{tag}>first\\nsecond\nthird</{tag}>");
            let xhtml = format!("<p>before\\n{native}\nafter</p>");
            assert_eq!(
                xhtml_text_line_breaks(xhtml).as_deref(),
                Some(format!("<p>before<br/>{native}<br/>after</p>").as_str()),
                "{tag}",
            );
        }
    }

    #[test]
    fn xhtml_line_breaks_preserve_bytes_through_foreign_integration_points() {
        const PREFIX: &str = r#"<p title="label&#10;detail">"#;
        const FOREIGN: &str = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg">"#,
            "<text>foreign\\nline\nnext</text>",
            r#"<foreignObject><div xmlns="http://www.w3.org/1999/xhtml">"#,
            "embedded\\nXHTML\nstays</div></foreignObject></svg>",
        );
        const SUFFIX: &str = r#"<strong title="keep &quot;quotes&quot;">"#;
        let xhtml = format!(
            "{PREFIX}first\\n&lt;b&gt; &amp; text<br />{FOREIGN}{SUFFIX}last\r\nline</strong></p>"
        );
        let expected = format!(
            "{PREFIX}first<br/>&lt;b&gt; &amp; text<br />{FOREIGN}{SUFFIX}last<br/>line</strong></p>"
        );
        assert_eq!(xhtml_text_line_breaks(xhtml), Some(expected));
    }

    #[test]
    fn xhtml_line_breaks_discard_edits_if_projection_fails() {
        assert_eq!(
            xhtml_text_line_breaks("<p>first\nsecond</p><span>".to_owned()),
            None
        );
        assert_eq!(
            xhtml_text_line_breaks("<p>first\n<![CDATA[second]]>tail</p>".to_owned()),
            None
        );
    }

    #[test]
    fn html_label_conversion_failure_keeps_escaped_text() {
        // An admitted custom HTML tag can still have a name that XML cannot serialize.
        let sanitized = "<label:part>first\\nsecond\r\nthird\rfourth\nfifth</label:part>";
        let fragment = html_text_label_fragment(sanitized, &mut |_| Ok(())).unwrap();
        assert_eq!(
            fragment,
            "<p>&lt;label:part&gt;first<br/>second<br/>third<br/>fourth<br/>fifth&lt;/label:part&gt;</p>"
        );
    }
}
