//! Class presentation binding, preparation, and complete SVG emission.

use merman_render_core::entities::decode_entities_minimal;
use merman_render_core::layout_work::OperationLayoutWorkControl;
use merman_render_core::math::MathRenderer;
use merman_render_core::text::{
    MERMAID_CREATE_TEXT_DEFAULT_WIDTH_PX, MermaidMarkdownAnalysis, TextMeasurer, TextStyle,
    WrapMode, analyze_mermaid_markdown, measure_mermaid_text_dimensions,
};
use merman_render_core::{Bounds, Error, Result};
use rustc_hash::FxHashMap;
use std::sync::Arc;

mod box_measure;
pub(crate) mod config;
#[cfg(feature = "layout-dagre")]
mod dagre;
#[cfg(feature = "layout-elk")]
mod elk_layout;
#[cfg(feature = "layout-grid")]
mod grid;
#[cfg(feature = "layout-layered")]
mod layered;
#[cfg(any(
    feature = "layout-dagre",
    feature = "layout-elk",
    feature = "layout-grid",
    feature = "layout-layered"
))]
mod layout_projection;
pub mod measured;
mod model;
mod native_theme;
pub(crate) mod node_binding;
mod preparation;
mod svg;
use self::box_measure::{ClassBoxMeasureCtx, class_box_dimensions};
pub use self::config::{ClassLayoutSettings, ClassRenderConfig};
#[cfg(feature = "layout-dagre")]
pub use self::dagre::debug_build_graph as debug_build_class_dagre_graph;
pub(crate) use self::native_theme::ClassNativeStyle;
#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
pub use layout_projection::terminal_path_for_edge;
#[cfg(any(
    feature = "layout-dagre",
    feature = "layout-elk",
    feature = "layout-grid",
    feature = "layout-layered"
))]
pub use layout_projection::{
    TerminalPos, apply_class_terminal_labels, calculate_point, compute_bounds,
    required_terminal_label_position,
};
pub use model::{
    ClassDiagramLayout, ClassNodeLabelPlan, ClassNodeRowMetrics, ClassPreparedHtmlLabel,
    ClassPreparedHtmlNodeLabels, ClassRenderItem, ClassRenderRoot, ClassRenderRootId,
    ClassRenderTree,
};
pub use node_binding::ClassNodeVisualPlan;
pub use preparation::{ClassPreparation, ClassRenderPlan, ClassRoutePlan};
#[doc(hidden)]
pub use svg::render_class_diagram_svg_with_title_cutouts;
#[cfg(feature = "layout-shoal")]
pub use svg::{
    ClassCanonicalEdge, ClassCanonicalRoutes, class_canonical_marker, class_native_canonical_marker,
};
pub use svg::{ClassSvgContext, ClassSvgRoute, render_class_diagram_svg_model_with_config};
mod theme;
use theme::ClassCssThemeBinding;
pub use theme::{ClassRelationThemePlan, ClassTextThemePlan};

pub type ClassDiagramModel = merman_model::families::class::ClassDiagram;
type ClassNode = merman_model::families::class::ClassNode;

pub(crate) const CLASS_CARDINALITY_FONT_SIZE_PX: f64 = 11.0;
pub(crate) const CLASS_SVG_EDGE_LABEL_PADDING_PX: f64 = 2.0;

/// Returns the fixed Mermaid text style used by class-relation cardinalities.
///
/// Cardinalities inherit the diagram font family, but Mermaid's stylesheet owns their size at
/// 11px independently of the base typography route. Layout and SVG emission must therefore use
/// this same style instead of the base label style.
pub(crate) fn class_cardinality_text_style(base: &TextStyle) -> TextStyle {
    TextStyle {
        font_family: base.font_family.clone(),
        font_size: CLASS_CARDINALITY_FONT_SIZE_PX,
        font_weight: None,
        font_style: None,
    }
}

pub(crate) fn class_node_requires_math(node: &ClassNode) -> bool {
    [
        node.label.as_str(),
        node.text.as_str(),
        node.type_param.as_str(),
    ]
    .into_iter()
    .chain(node.annotations.iter().map(String::as_str))
    .chain(
        node.members
            .iter()
            .chain(node.methods.iter())
            .map(|member| member.display_text.as_str()),
    )
    .any(merman_render_core::math::contains_delimited_math)
}

pub fn class_requires_math(model: &ClassDiagramModel) -> bool {
    model
        .classes()
        .any(|(_, class)| class_node_requires_math(class.node))
        || model.relations().any(|relation| {
            merman_render_core::math::contains_delimited_math(&relation.title)
                || relation
                    .relation_title_1
                    .as_deref()
                    .is_some_and(merman_render_core::math::contains_delimited_math)
                || relation
                    .relation_title_2
                    .as_deref()
                    .is_some_and(merman_render_core::math::contains_delimited_math)
        })
        || model
            .notes()
            .map(|note| note.note.text.as_str())
            .chain(
                model
                    .interfaces()
                    .map(|iface| iface.interface.label.as_str()),
            )
            .chain(model.namespaces().flat_map(|(_, namespace)| {
                [
                    namespace.namespace.label.as_str(),
                    namespace.namespace.id.as_str(),
                ]
            }))
            .any(merman_render_core::math::contains_delimited_math)
}

/// Estimates the source-backed graph preparation work shared by Class Dagre and ELK layouts.
///
/// Both backends share source measurements. The conservative family allowance also covers Dagre
/// namespace extraction, which scans edges while copying nested descendants, in addition to the
/// linear measurement and projection baseline.
pub fn class_layout_work_units(
    model: &ClassDiagramModel,
    work_control: &OperationLayoutWorkControl,
) -> Result<usize> {
    let complexity = merman_model::resources::ClassComplexity::from_model(model);
    let baseline = work_control.checked_mul(
        work_control.checked_add(complexity.nodes, complexity.edges)?,
        4,
    )?;
    if complexity.namespaces == 0 || complexity.edges == 0 {
        return Ok(baseline);
    }

    let depth = complexity.namespace_depth.max(1);
    let namespace_edge_scans = work_control.checked_mul(
        work_control.checked_mul(complexity.namespaces, complexity.edges)?,
        depth,
    )?;
    let extraction_edge_scans = work_control.checked_mul(complexity.nodes, complexity.edges)?;
    work_control.checked_add(
        work_control.checked_add(baseline, namespace_edge_scans)?,
        extraction_edge_scans,
    )
}

pub(crate) fn class_member_display_text(
    member: &merman_model::families::class::ClassMember,
) -> String {
    // Mermaid ClassMember.parseMember preserves internal attribute whitespace in `text`;
    // shapeUtil.addText passes that text directly to createText, including spaces around ':'.
    member.display_text.trim().to_string()
}

pub(crate) fn class_member_create_text_input(
    member: &merman_model::families::class::ClassMember,
) -> String {
    node_binding::class_generic_member_source(member, ["<", ">"])
        .unwrap_or_else(|| class_member_display_text(member))
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn normalize_dir(direction: &str) -> String {
    match direction.trim().to_uppercase().as_str() {
        "TB" | "TD" => "TB".to_string(),
        "BT" => "BT".to_string(),
        "LR" => "LR".to_string(),
        "RL" => "RL".to_string(),
        other => other.to_string(),
    }
}

fn class_dom_decl_order_index(dom_id: &str) -> usize {
    dom_id
        .rsplit_once('-')
        .and_then(|(_, suffix)| suffix.parse::<usize>().ok())
        .unwrap_or(usize::MAX)
}

pub fn class_namespace_ids_in_decl_order(model: &ClassDiagramModel) -> Vec<&str> {
    let mut namespaces: Vec<_> = model.namespaces().map(|(_, namespace)| namespace).collect();
    namespaces.sort_by(|lhs, rhs| {
        class_dom_decl_order_index(lhs.dom_id)
            .cmp(&class_dom_decl_order_index(rhs.dom_id))
            .then_with(|| lhs.id.cmp(&rhs.id))
    });
    namespaces
        .into_iter()
        .map(|ns| ns.namespace.id.as_str())
        .collect()
}

pub fn class_namespace_label<'a>(model: &'a ClassDiagramModel, id: &'a str) -> &'a str {
    model
        .namespace(id)
        .and_then(|ns| {
            let label = ns.namespace.label.as_str();
            (!label.is_empty()).then_some(label)
        })
        .unwrap_or(id)
}

/// Mermaid 12.4.1 `ClassDB.getNamespaceLayoutIds()` disambiguation map.
///
/// When a namespace shares an identifier with a class, note, or lollipop interface, Mermaid emits
/// the namespace cluster with layout ID `{id}-namespace` (or `{id}-namespace-{n}` on further
/// collisions) while keeping its displayed label unchanged.
#[derive(Debug, Default)]
pub struct ClassNamespaceLayoutIds {
    layout_by_semantic: FxHashMap<String, String>,
    semantic_by_layout: FxHashMap<String, String>,
}

impl ClassNamespaceLayoutIds {
    pub fn new(model: &ClassDiagramModel) -> Self {
        let classes = &model.model().classes;
        let namespaces = &model.model().namespaces;
        let mut note_ids = std::collections::HashSet::new();
        for note in model.notes() {
            note_ids.insert(note.id);
        }
        for note in &model.model().notes {
            note_ids.insert(note.id.as_str());
        }
        let mut interface_ids = std::collections::HashSet::new();
        for iface in model.interfaces() {
            interface_ids.insert(iface.id);
        }
        for iface in &model.model().interfaces {
            interface_ids.insert(iface.id.as_str());
        }
        let mut class_payload_ids = std::collections::HashSet::new();
        for (_, class) in model.classes() {
            class_payload_ids.insert(class.node.id.as_str());
        }
        let mut assigned = std::collections::HashSet::new();
        let mut layout_by_semantic = FxHashMap::default();
        let mut semantic_by_layout = FxHashMap::default();
        for namespace_id in namespaces.keys() {
            let ns = namespace_id.as_str();
            if !classes.contains_key(ns) && !note_ids.contains(ns) && !interface_ids.contains(ns) {
                continue;
            }
            let is_taken = |candidate: &str, assigned: &std::collections::HashSet<String>| {
                classes.contains_key(candidate)
                    || class_payload_ids.contains(candidate)
                    || namespaces.contains_key(candidate)
                    || note_ids.contains(candidate)
                    || interface_ids.contains(candidate)
                    || assigned.contains(candidate)
            };
            let mut layout_id = format!("{ns}-namespace");
            let mut n = 1usize;
            while is_taken(&layout_id, &assigned) {
                layout_id = format!("{ns}-namespace-{n}");
                n += 1;
            }
            assigned.insert(layout_id.clone());
            semantic_by_layout.insert(layout_id.clone(), ns.to_owned());
            layout_by_semantic.insert(ns.to_owned(), layout_id);
        }
        Self {
            layout_by_semantic,
            semantic_by_layout,
        }
    }

    pub fn layout_id<'a>(&'a self, semantic_id: &'a str) -> &'a str {
        self.layout_by_semantic
            .get(semantic_id)
            .map(String::as_str)
            .unwrap_or(semantic_id)
    }

    pub fn semantic_id<'a>(&'a self, layout_id: &'a str) -> &'a str {
        self.semantic_by_layout
            .get(layout_id)
            .map(String::as_str)
            .unwrap_or(layout_id)
    }
}

pub type Rect = merman_render_core::euclid_box::Box2;

#[cfg(any(
    feature = "layout-dagre",
    feature = "layout-elk",
    feature = "layout-grid",
    feature = "layout-layered",
    test
))]
#[derive(Debug)]
pub struct EdgeTerminalMetrics {
    pub start_left: Option<(f64, f64)>,
    pub start_right: Option<(f64, f64)>,
    pub end_left: Option<(f64, f64)>,
    pub end_right: Option<(f64, f64)>,
    pub start_marker: f64,
    pub end_marker: f64,
    #[cfg(feature = "layout-elk")]
    pub start_arrow_type: Option<&'static str>,
    #[cfg(feature = "layout-elk")]
    pub end_arrow_type: Option<&'static str>,
}

fn write_class_relation_dom_id(out: &mut String, from: &str, to: &str, ordinal: usize) {
    use std::fmt::Write as _;
    let _ = write!(out, "id_{from}_{to}_{ordinal}");
}

pub(crate) fn class_arrow_type_for_relation_end(ty: i32) -> Option<&'static str> {
    match ty {
        0 => Some("aggregation"),
        1 => Some("extension"),
        2 => Some("composition"),
        3 => Some("dependency"),
        4 => Some("lollipop"),
        _ => None,
    }
}

pub(crate) fn class_math_label_metrics(
    text: &str,
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
    max_width_px: Option<f64>,
    mermaid_config: &merman_model::presentation::PresentationConfig,
    math_renderer: Option<&(dyn MathRenderer + Send + Sync)>,
) -> Option<merman_render_core::text::TextMetrics> {
    if !merman_render_core::math::contains_delimited_math(text) {
        return None;
    }
    let math_renderer = math_renderer?;
    merman_render_core::math::math_label_metrics_for_layout(
        merman_render_core::math::MathLabelMetricsRequest {
            measurer,
            raw_label: text,
            style,
            max_width_px,
            wrap_mode: WrapMode::HtmlLike,
            config: mermaid_config,
            math_renderer: Some(math_renderer),
        },
    )
}

pub(crate) fn class_svg_empty_markdown_fallback(text: &str) -> Option<String> {
    if text.is_empty()
        || analyze_class_svg_markdown(text)
            .lines
            .iter()
            .flatten()
            .any(|(word, _)| !word.is_empty())
    {
        return None;
    }
    // Pinned shapeUtil.addText restores the first SVG row when createText produced no text.
    let first = text.chars().next()?;
    let remaining = text[first.len_utf8()..]
        .replace("&gt;", ">")
        .replace("&lt;", "<");
    Some(format!("{first}{}", remaining.trim()))
}

fn mermaid_class_svg_create_text_width_px(
    measurer: &dyn TextMeasurer,
    text: &str,
    style: &TextStyle,
    wrap_probe_font_size: f64,
) -> Option<f64> {
    let wrap_probe_style = TextStyle {
        font_family: style
            .font_family
            .clone()
            .or_else(|| Some("Arial".to_string())),
        font_size: wrap_probe_font_size.max(1.0),
        font_weight: None,
        font_style: None,
    };
    let width = class_html_create_text_width_px(text, measurer, &wrap_probe_style);
    (width > 0).then_some(width as f64)
}

pub(crate) fn class_calculate_text_width_like_mermaid_px(
    text: &str,
    measurer: &dyn TextMeasurer,
    calc_text_style: &TextStyle,
) -> i64 {
    measure_mermaid_text_dimensions(measurer, text, calc_text_style).width
}

pub(crate) fn class_html_create_text_width_px(
    text: &str,
    measurer: &dyn TextMeasurer,
    calc_text_style: &TextStyle,
) -> i64 {
    class_calculate_text_width_like_mermaid_px(text, measurer, calc_text_style) + 50
}

pub(crate) fn class_effective_text_style<'a>(
    base: &'a TextStyle,
    css_style: &str,
) -> std::borrow::Cow<'a, TextStyle> {
    let mut cascade = merman_render_core::mermaid_style::TextStyleCascade::new(
        base,
        merman_render_core::mermaid_style::CssFontSizeContext::uniform(base.font_size),
    );
    merman_render_core::mermaid_style::visit_parsed_style_declarations(css_style, |declaration| {
        cascade.observe_declaration(&declaration);
    });
    cascade.finish()
}

pub(crate) fn class_native_svg_font_family(node: &ClassNode) -> Option<String> {
    use merman_render_core::mermaid_style::{
        CssFontSizeContext, TextStyleCascade, parse_style_declaration,
    };

    let inherited = TextStyle::default();
    let mut cascade =
        TextStyleCascade::new(&inherited, CssFontSizeContext::uniform(inherited.font_size));
    for declaration in node
        .styles
        .iter()
        .filter_map(|raw| parse_style_declaration(raw))
    {
        if declaration.property() == "font-family" {
            cascade.observe_declaration(&declaration);
        }
    }
    match cascade.finish() {
        std::borrow::Cow::Owned(style) => style.font_family,
        std::borrow::Cow::Borrowed(_) => None,
    }
}

pub(crate) fn class_svg_text_with_family<'a>(
    base: &'a TextStyle,
    family: Option<&str>,
) -> std::borrow::Cow<'a, TextStyle> {
    match family {
        Some(family) => std::borrow::Cow::Owned(TextStyle {
            font_family: Some(family.to_owned()),
            ..base.clone()
        }),
        None => std::borrow::Cow::Borrowed(base),
    }
}

pub(crate) fn class_svg_row_text_style<'a>(
    base: &'a TextStyle,
    css_style: &str,
    literal_fallback: bool,
) -> std::borrow::Cow<'a, TextStyle> {
    let mut style = class_effective_text_style(base, css_style);
    // Pinned createText writes normal on each inner tspan. The empty-Markdown
    // fallback resets style too, but its empty weight attribute inherits the row.
    if style
        .font_style
        .as_deref()
        .is_some_and(|value| value != "normal")
    {
        style.to_mut().font_style = Some("normal".to_owned());
    }
    if !literal_fallback
        && style
            .font_weight
            .as_deref()
            .is_some_and(|value| value != "normal")
    {
        style.to_mut().font_weight = Some("normal".to_owned());
    }
    style
}

pub(crate) fn class_html_node_text_style<'a>(
    base: &'a TextStyle,
    group_style: &str,
    span_style: &str,
) -> std::borrow::Cow<'a, TextStyle> {
    // The nodeLabel span is a child of the row/title group, so its declarations win
    // over inherited group values even when the group's declaration is important.
    let group = class_effective_text_style(base, group_style);
    if span_style.is_empty() {
        group
    } else {
        std::borrow::Cow::Owned(class_effective_text_style(&group, span_style).into_owned())
    }
}

pub(crate) fn class_html_measure_label_metrics(
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
    text: &str,
    max_width_px: i64,
    css_style: &str,
) -> merman_render_core::text::TextMetrics {
    class_prepare_html_label(measurer, style, text, max_width_px, css_style).metrics
}

pub(crate) fn class_prepare_html_label(
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
    text: &str,
    max_width_px: i64,
    css_style: &str,
) -> ClassPreparedHtmlLabel {
    let max_width = Some(max_width_px.max(1) as f64);
    let effective_style = class_effective_text_style(style, css_style);
    let style = effective_style.as_ref();
    let xhtml = merman_render_core::text::mermaid_markdown_to_xhtml_label_fragment(text, true);
    // HTML rem is relative to the host document, independently of node typography.
    let mut metrics = merman_render_core::text::measure_xhtml_label_fragment_with_terminal_fonts(
        measurer, &xhtml, style, max_width, 16.0,
    );

    let rendered_width = metrics.width;
    if metrics.line_count == 1
        && rendered_width > 0.0
        && rendered_width < max_width_px.max(1) as f64 - 0.01
    {
        metrics.height =
            metrics
                .height
                .max(merman_render_core::text::flowchart_html_line_height_px(
                    style.font_size,
                ));
        metrics.line_count = 1;
    }

    ClassPreparedHtmlLabel {
        metrics,
        max_width_px,
        xhtml,
        math: None,
        unprepared_math: false,
    }
}

pub(crate) fn class_normalize_xhtml_br_tags(html: &str) -> String {
    html.replace("<br>", "<br />")
        .replace("<br/>", "<br />")
        .replace("<br >", "<br />")
        .replace("</br>", "<br />")
        .replace("</br/>", "<br />")
        .replace("</br />", "<br />")
        .replace("</br >", "<br />")
}

pub(crate) fn class_note_html_fragment(
    note_src: &str,
    mermaid_config: &merman_model::presentation::PresentationConfig,
) -> String {
    let note_html = note_src.replace("\r\n", "\n").replace('\n', "<br />");
    let note_html = merman_markup::sanitize::sanitize_xhtml(&note_html, mermaid_config.as_config());
    class_normalize_xhtml_br_tags(&note_html)
}

fn measure_unwrapped_xhtml_label_fragment(
    measurer: &dyn TextMeasurer,
    fragment: &str,
    style: &TextStyle,
    root_font_size: f64,
) -> merman_render_core::text::TextMetrics {
    merman_render_core::text::measure_xhtml_label_fragment_with_terminal_fonts(
        measurer,
        fragment,
        style,
        None,
        root_font_size,
    )
}

pub(crate) fn class_html_measure_note_metrics(
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
    note_src: &str,
    mermaid_config: &merman_model::presentation::PresentationConfig,
) -> merman_render_core::text::TextMetrics {
    let html = class_note_html_fragment(note_src, mermaid_config);
    // Like the other Class XHTML labels, rem resolves against the host document,
    // independently of the diagram's inherited font size.
    measure_unwrapped_xhtml_label_fragment(measurer, &html, style, 16.0)
}

pub(crate) fn analyze_class_svg_markdown(text: &str) -> MermaidMarkdownAnalysis {
    analyze_mermaid_markdown(text, true)
}

/// Prepared createText words shared by Class layout and SVG emission.
#[derive(Debug)]
pub(crate) struct ClassSvgLabel {
    analysis: MermaidMarkdownAnalysis,
}

// Notes retain their existing family boundary and decoded-model provenance.
pub(crate) type ClassSvgNoteLabel = ClassSvgLabel;

#[derive(Debug)]
pub(crate) struct ClassSvgTitleLabel {
    label: ClassSvgLabel,
    literal_first_row: bool,
}

#[derive(Debug)]
pub(crate) struct ClassPreparedSvgTitle {
    pub(crate) label: ClassSvgTitleLabel,
    pub(crate) metrics: merman_render_core::text::TextMetrics,
    _retained_reservation: Option<merman_render_core::resources::PreparedTextRetainedReservation>,
}

/// SVG-only preparations belong to the family operation, not its public layout projection.
#[derive(Debug, Default)]
pub struct ClassPreparedLabels {
    pub(crate) titles_by_id: FxHashMap<String, ClassPreparedSvgTitle>,
    pub(crate) edges_by_id: FxHashMap<String, ClassPreparedSvgEdgeLabel>,
    pub(crate) edge_math: FxHashMap<String, ClassPreparedMath>,
    pub(super) has_node_math: bool,
    note_math: FxHashMap<String, ClassPreparedMath>,
    namespace_math: FxHashMap<String, ClassPreparedMath>,
    interface_math: FxHashMap<String, ClassPreparedMath>,
    terminal_math: FxHashMap<String, [Option<ClassPreparedMath>; 2]>,
    #[cfg(feature = "layout-grid")]
    grid_by_id: FxHashMap<String, grid::ClassGridLabel>,
    #[cfg(feature = "layout-layered")]
    layered: layered::Paint,
}

#[derive(Debug)]
pub(crate) struct ClassPreparedMath {
    pub(crate) label: Arc<merman_render_core::math::PreparedMathLabel>,
    _retained: merman_render_core::resources::PreparedTextRetainedReservation,
}

impl ClassPreparedMath {
    fn prepare(
        (id, text): (&str, &str),
        (config, render): (
            &merman_model::presentation::PresentationConfig,
            &ClassRenderConfig,
        ),
        measurer: &dyn TextMeasurer,
        (math_renderer, work): (
            Option<&(dyn MathRenderer + Send + Sync)>,
            Option<&mut OperationLayoutWorkControl>,
        ),
        max_width: f64,
    ) -> Result<Option<Self>> {
        Self::prepare_styled(
            ("edge-label", id, text),
            (config, render.text_style(), &render.label_ink),
            measurer,
            (math_renderer, work),
            Some(max_width),
        )
    }

    fn prepare_styled(
        (role, id, text): (&'static str, &str, &str),
        (config, style, ink): (
            &merman_model::presentation::PresentationConfig,
            &TextStyle,
            &str,
        ),
        measurer: &dyn TextMeasurer,
        (math_renderer, work): (
            Option<&(dyn MathRenderer + Send + Sync)>,
            Option<&mut OperationLayoutWorkControl>,
        ),
        max_width: Option<f64>,
    ) -> Result<Option<Self>> {
        use merman_model::family::DiagramFamilyId;
        use merman_render_core::math::{PrepareMathLabelRequest, PreparedMathOccurrenceId};

        if !merman_render_core::math::contains_delimited_math(text) {
            return Ok(None);
        }
        let (Some(renderer), Some(work)) = (math_renderer, work) else {
            return Ok(None);
        };
        let occurrence = PreparedMathOccurrenceId::keyed(DiagramFamilyId::CLASS, role, id);
        let owner_bytes = std::mem::size_of::<(String, Self)>()
            .saturating_add(std::mem::size_of::<usize>())
            .saturating_add(id.len());
        let request = PrepareMathLabelRequest::flowchart(
            text,
            config,
            style,
            ink,
            max_width,
            WrapMode::HtmlLike,
        )
        .with_text_measurer(measurer)
        .with_occurrence_id(&occurrence)
        .with_owner_retained_bytes(owner_bytes);
        let Some(label) = work.prepare_renderer_owned_math_label(renderer, request)? else {
            return Ok(None);
        };
        let retained = work.reserve_prepared_text_retained_bytes(
            label.retained_bytes().saturating_add(owner_bytes),
        )?;
        Ok(Some(Self {
            label,
            _retained: retained,
        }))
    }
}

impl ClassPreparedLabels {
    fn prepared_math_evidence(
        &self,
        layout: &ClassDiagramLayout,
        work: &Arc<merman_render_core::resources::OperationWorkMeter>,
    ) -> Result<merman_render_core::math::PreparedMathEvidenceLease> {
        use merman_render_core::math::PreparedMathEvidenceLease;

        if self.edge_math.is_empty()
            && !self.has_node_math
            && self.note_math.is_empty()
            && self.namespace_math.is_empty()
            && self.interface_math.is_empty()
            && self.terminal_math.is_empty()
        {
            return Ok(PreparedMathEvidenceLease::default());
        }
        work.charge(
            layout
                .edges
                .len()
                .saturating_add(layout.nodes.len())
                .saturating_add(layout.clusters.len()),
        )?;
        let edges = layout.edges.iter().filter_map(|edge| {
            edge.label.as_ref()?;
            self.edge_math
                .get(&edge.id)
                .map(|math| (math.label.as_ref(), 1))
        });
        let nodes = layout
            .nodes
            .iter()
            .filter_map(|node| layout.class_label_plans_by_id.get(&node.id))
            .flat_map(|plan| plan.math_labels())
            .map(|math| (math.label.as_ref(), 1));
        let loose_nodes = layout.nodes.iter().flat_map(|node| {
            [
                self.note_math.get(&node.id),
                self.interface_math.get(&node.id),
            ]
            .into_iter()
            .flatten()
        });
        let namespaces = layout
            .clusters
            .iter()
            .filter_map(|cluster| self.namespace_math.get(&cluster.id));
        let terminals = layout.edges.iter().flat_map(|edge| {
            self.terminal_math
                .get(&edge.id)
                .into_iter()
                .flat_map(|[start, end]| {
                    [
                        (
                            start.as_ref(),
                            [&edge.start_label_left, &edge.start_label_right],
                        ),
                        (end.as_ref(), [&edge.end_label_left, &edge.end_label_right]),
                    ]
                    .into_iter()
                    .filter_map(|(math, placements)| {
                        let count = placements
                            .into_iter()
                            .flatten()
                            .filter(|label| label.width > 0.0 && label.height > 0.0)
                            .count();
                        math.zip((count > 0).then_some(count))
                            .map(|(math, count)| (math.label.as_ref(), count))
                    })
                })
        });
        let loose_labels = loose_nodes
            .chain(namespaces)
            .map(|math| (math.label.as_ref(), 1));
        PreparedMathEvidenceLease::for_labels(
            edges.chain(nodes).chain(loose_labels).chain(terminals),
            work,
        )
    }
}

#[cfg(all(feature = "layout-layered", feature = "layout-dagre"))]
impl ClassPreparedLabels {
    /// Marks the fresh Dagre artifact when the caller admitted a retry from Layered.
    fn mark_layered_dagre_fallback(&mut self) {
        self.layered = layered::Paint::DagreFallback;
    }
}

#[derive(Debug)]
pub(crate) struct ClassPreparedSvgEdgeLabel {
    pub(crate) label: ClassSvgLabel,
    pub(crate) text_bounds: Bounds,
    _retained_reservation: Option<merman_render_core::resources::PreparedTextRetainedReservation>,
}

impl ClassNodeLabelPlan {
    fn reserve_retained_bytes(
        &mut self,
        id_capacity: usize,
        work_control: &OperationLayoutWorkControl,
    ) -> Result<()> {
        let (heap_bytes, reservation) = match self {
            Self::RowMetrics(rows) => (
                rows.members
                    .capacity()
                    .saturating_add(rows.methods.capacity())
                    .saturating_mul(std::mem::size_of::<merman_render_core::text::TextMetrics>()),
                &mut rows._retained_reservation,
            ),
            Self::PreparedHtml(labels) => {
                let row_bytes = labels
                    .members
                    .capacity()
                    .saturating_add(labels.methods.capacity())
                    .saturating_mul(std::mem::size_of::<ClassPreparedHtmlLabel>());
                let heap_bytes = labels.labels().fold(row_bytes, |bytes, label| {
                    bytes.saturating_add(label.xhtml.capacity())
                });
                (heap_bytes, &mut labels._retained_reservation)
            }
        };
        // Include the map entry/control allowance, key, and Arc allocation with both counters.
        // The lease lives inside that allocation, so every layout/plan Arc shares its lifetime.
        let bytes = std::mem::size_of::<(String, Arc<Self>)>()
            .saturating_add(std::mem::size_of::<usize>())
            .saturating_add(id_capacity)
            .saturating_add(std::mem::size_of::<Self>())
            .saturating_add(2 * std::mem::size_of::<usize>())
            .saturating_add(heap_bytes);
        *reservation = Some(work_control.reserve_prepared_text_retained_bytes(bytes)?);
        Ok(())
    }
}

impl ClassPreparedSvgTitle {
    fn reserve_retained_bytes(
        &mut self,
        id: &str,
        work_control: &OperationLayoutWorkControl,
    ) -> Result<()> {
        let bytes = std::mem::size_of::<(String, Self)>()
            .saturating_add(std::mem::size_of::<usize>())
            .saturating_add(id.len())
            .saturating_add(self.label.label.retained_heap_bytes());
        self._retained_reservation =
            Some(work_control.reserve_prepared_text_retained_bytes(bytes)?);
        Ok(())
    }
}

impl ClassSvgTitleLabel {
    pub(crate) fn new(source: &str, wrapped: &str) -> Self {
        let mut label = ClassSvgLabel::new(wrapped);
        for (word, _) in label.analysis.lines.iter_mut().flatten() {
            *word =
                merman_render_core::entities::decode_svg_text_content_entities(word).into_owned();
        }
        let content = label
            .lines()
            .iter()
            .map(|words| {
                words
                    .iter()
                    .map(|(word, _)| word.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<String>();
        // shapeUtil.addText replaces only the first outer tspan after createText.
        let literal_first_row = content.is_empty() || content.contains("&gt");
        if literal_first_row {
            let first = source.chars().next();
            let mut fallback = first.map_or_else(String::new, |first| {
                let tail = &source[first.len_utf8()..];
                let rest = tail.replace("&gt;", ">").replace("&lt;", "<");
                format!(
                    "{first}{}{rest}",
                    if tail.starts_with(' ') { " " } else { "" },
                    rest = rest.trim()
                )
            });
            if fallback == "undefined" {
                fallback.clear();
            }
            if label.analysis.lines.is_empty() {
                label.analysis.lines.push(Vec::new());
            }
            label.analysis.lines[0] = vec![(
                fallback,
                merman_render_core::text::inline_html::MermaidMarkdownWordType::Normal,
            )];
        }
        Self {
            label,
            literal_first_row,
        }
    }

    pub(crate) fn lines(
        &self,
    ) -> &[Vec<(
        String,
        merman_render_core::text::inline_html::MermaidMarkdownWordType,
    )>] {
        self.label.lines()
    }

    pub(crate) fn literal_first_row(&self) -> bool {
        self.literal_first_row
    }

    #[cfg(test)]
    fn plain_text(&self) -> String {
        self.label.plain_text()
    }

    pub(crate) fn metrics(
        &self,
        measurer: &dyn TextMeasurer,
        style: &TextStyle,
    ) -> merman_render_core::text::TextMetrics {
        let weight = style.font_weight.as_deref().unwrap_or("bolder");
        let role = ClassTitleMeasurer {
            inner: measurer,
            weight,
        };
        let mut metrics = merman_render_core::text::measure_svg_markdown_word_lines(
            &role,
            self.lines(),
            style,
            merman_render_core::text::inline_html::SvgTextEntityMode::DecodedModel,
        );
        if self.lines().iter().flatten().all(|(_, kind)| {
            *kind == merman_render_core::text::inline_html::MermaidMarkdownWordType::Normal
        }) {
            let mut role_style = style.clone();
            role_style.font_weight = Some(weight.to_owned());
            role_style.font_style = Some("normal".to_owned());
            metrics.width = self
                .lines()
                .iter()
                .map(|words| {
                    let row = words
                        .iter()
                        .map(|(word, _)| word.as_str())
                        .collect::<Vec<_>>()
                        .join(" ");
                    measurer.measure_svg_tspan_text_bbox_width_px(&row, &role_style)
                })
                .fold(0.0_f64, f64::max);
        }
        metrics
    }
}

/// addText clears every title tspan's weight, including strong and emphasis runs.
struct ClassTitleMeasurer<'a> {
    inner: &'a dyn TextMeasurer,
    weight: &'a str,
}

impl ClassTitleMeasurer<'_> {
    fn role_style(&self, style: &TextStyle) -> TextStyle {
        TextStyle {
            font_weight: Some(self.weight.to_owned()),
            ..style.clone()
        }
    }
}

impl TextMeasurer for ClassTitleMeasurer<'_> {
    fn cancellation_requested(&self) -> bool {
        self.inner.cancellation_requested()
    }

    fn measure(&self, text: &str, style: &TextStyle) -> merman_render_core::text::TextMetrics {
        self.inner.measure(text, &self.role_style(style))
    }

    fn measure_wrapped(
        &self,
        text: &str,
        style: &TextStyle,
        max_width: Option<f64>,
        wrap_mode: WrapMode,
    ) -> merman_render_core::text::TextMetrics {
        self.inner
            .measure_wrapped(text, &self.role_style(style), max_width, wrap_mode)
    }

    fn measure_svg_text_computed_length_px(&self, text: &str, style: &TextStyle) -> f64 {
        self.inner
            .measure_svg_text_computed_length_px(text, &self.role_style(style))
    }

    fn measure_svg_tspan_text_bbox_width_px(&self, text: &str, style: &TextStyle) -> f64 {
        self.inner
            .measure_svg_tspan_text_bbox_width_px(text, &self.role_style(style))
    }

    fn measure_svg_tspan_text_bbox_height_px(&self, text: &str, style: &TextStyle) -> f64 {
        self.inner
            .measure_svg_tspan_text_bbox_height_px(text, &self.role_style(style))
    }

    fn measure_svg_create_text_bbox_y_offset_px(&self, text: &str, style: &TextStyle) -> f64 {
        self.inner
            .measure_svg_create_text_bbox_y_offset_px(text, &self.role_style(style))
    }
}

impl ClassSvgLabel {
    pub(crate) fn from_type_source(
        source: &str,
        measurer: &dyn TextMeasurer,
        style: &TextStyle,
        probe_style: &TextStyle,
        wrap_probe_font_size: f64,
        wrap_mode: WrapMode,
    ) -> Self {
        use merman_render_core::text::inline_html::SvgTextEntityMode;

        let source = source.strip_prefix('\\').unwrap_or(source);
        let mut label = Self::new(source);
        // Protect type delimiters while tokenizing Markdown, then wrap the literal words.
        // Splitting the source spelling could split an entity into different display rows.
        for (word, _) in label.analysis.lines.iter_mut().flatten() {
            if let std::borrow::Cow::Owned(decoded) =
                SvgTextEntityMode::CreateTextSource.visible_word(word)
            {
                *word = decoded;
            }
        }
        if label.analysis.all_runs_normal()
            && matches!(wrap_mode, WrapMode::SvgLike | WrapMode::SvgLikeSingleRun)
        {
            let width = mermaid_class_svg_create_text_width_px(
                measurer,
                source,
                probe_style,
                wrap_probe_font_size,
            );
            label.analysis.lines = merman_render_core::text::wrap_markdown_word_lines(
                measurer,
                label.lines(),
                style,
                width,
                wrap_mode,
                true,
                SvgTextEntityMode::DecodedModel,
            );
            label.analysis.line_count = label.analysis.lines.len();
        }
        label
    }

    pub(crate) fn type_metrics(
        &self,
        measurer: &dyn TextMeasurer,
        style: &TextStyle,
    ) -> merman_render_core::text::TextMetrics {
        merman_render_core::text::measure_svg_markdown_word_lines(
            measurer,
            self.lines(),
            style,
            merman_render_core::text::inline_html::SvgTextEntityMode::DecodedModel,
        )
    }

    fn retained_heap_bytes(&self) -> usize {
        self.analysis.lines.iter().fold(
            self.analysis
                .lines
                .capacity()
                .saturating_mul(std::mem::size_of::<
                    Vec<(
                        String,
                        merman_render_core::text::inline_html::MermaidMarkdownWordType,
                    )>,
                >()),
            |bytes, line| {
                line.iter().fold(
                    bytes.saturating_add(line.capacity().saturating_mul(std::mem::size_of::<(
                        String,
                        merman_render_core::text::inline_html::MermaidMarkdownWordType,
                    )>())),
                    |bytes, (word, _)| bytes.saturating_add(word.capacity()),
                )
            },
        )
    }

    pub(crate) fn plain_text(&self) -> String {
        self.lines()
            .iter()
            .map(|words| {
                words
                    .iter()
                    .map(|(word, _)| word.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn edge(decoded_text: &str, measurer: &dyn TextMeasurer, style: &TextStyle) -> Self {
        let text = decoded_text
            .strip_prefix('`')
            .and_then(|text| text.strip_suffix('`'))
            .unwrap_or(decoded_text);
        let mut label = Self::new(text);
        label.analysis.lines = merman_render_core::text::wrap_markdown_word_lines(
            measurer,
            label.lines(),
            style,
            Some(MERMAID_CREATE_TEXT_DEFAULT_WIDTH_PX),
            WrapMode::SvgLike,
            true,
            merman_render_core::text::inline_html::SvgTextEntityMode::DecodedModel,
        );
        label.analysis.line_count = label.analysis.lines.len();
        label
    }

    pub(crate) fn new(decoded_text: &str) -> Self {
        Self {
            analysis: analyze_class_svg_markdown(decoded_text),
        }
    }

    pub(crate) fn lines(
        &self,
    ) -> &[Vec<(
        String,
        merman_render_core::text::inline_html::MermaidMarkdownWordType,
    )>] {
        &self.analysis.lines
    }

    fn single_line_plain_width(
        &self,
        measurer: &dyn TextMeasurer,
        style: &TextStyle,
    ) -> Option<f64> {
        if self.analysis.line_count != 1 || !self.analysis.all_runs_normal() {
            return None;
        }
        let text = self.plain_text();
        if text.is_empty() {
            return None;
        }
        let style = merman_render_core::text::inline_html::svg_markdown_word_style(
            style,
            merman_render_core::text::inline_html::MermaidMarkdownWordType::Normal,
        );
        let (left, right) = measurer.measure_svg_text_bbox_x(&text, &style);
        let width = left + right;
        (width.is_finite() && width > 0.0).then_some(width)
    }

    pub(crate) fn metrics(
        &self,
        measurer: &dyn TextMeasurer,
        style: &TextStyle,
    ) -> merman_render_core::text::TextMetrics {
        let mut metrics = merman_render_core::text::measure_svg_markdown_word_lines(
            measurer,
            self.lines(),
            style,
            merman_render_core::text::inline_html::SvgTextEntityMode::DecodedModel,
        );
        if let Some(width) = self.single_line_plain_width(measurer, style) {
            metrics.width = width;
        }
        metrics
    }

    pub(crate) fn bbox_y_offset(&self, measurer: &dyn TextMeasurer, style: &TextStyle) -> f64 {
        self.lines()
            .first()
            .into_iter()
            .flatten()
            .map(|(word, kind)| {
                let style =
                    merman_render_core::text::inline_html::svg_markdown_word_style(style, *kind);
                measurer.measure_svg_create_text_bbox_y_offset_px(word, &style)
            })
            .reduce(f64::min)
            .unwrap_or(0.0)
    }

    fn centered_bounds(&self, measurer: &dyn TextMeasurer, style: &TextStyle) -> Bounds {
        let mut horizontal: Option<(f64, f64)> = None;
        let mut vertical: Option<(f64, f64)> = None;
        for (row_index, row) in self.lines().iter().enumerate() {
            if measurer.cancellation_requested() {
                break;
            }
            let mut advance = 0.0;
            let mut row_bounds: Option<(f64, f64)> = None;
            for (word_index, (word, kind)) in row.iter().enumerate() {
                if measurer.cancellation_requested() {
                    break;
                }
                let text = if word_index == 0 {
                    std::borrow::Cow::Borrowed(word.as_str())
                } else {
                    std::borrow::Cow::Owned(format!(" {word}"))
                };
                let face =
                    merman_render_core::text::inline_html::svg_markdown_word_style(style, *kind);
                let word_advance = measurer.measure_svg_text_computed_length_px(&text, &face);
                if !merman_render_core::text::trim_html_collapsible_ascii_whitespace(word)
                    .is_empty()
                {
                    let (left, right) = measurer.measure_svg_text_bbox_x(&text, &face);
                    let center = advance + word_advance / 2.0;
                    let min = center - left;
                    let max = center + right;
                    row_bounds =
                        Some(row_bounds.map_or((min, max), |(x0, x1)| (x0.min(min), x1.max(max))));
                    let top = measurer.measure_svg_create_text_bbox_y_offset_px(&text, &face)
                        + row_index as f64 * style.font_size * 1.1;
                    let height = measurer.measure_svg_tspan_text_bbox_height_px(&text, &face);
                    if height > 0.0 {
                        let bottom = top + height;
                        vertical = Some(
                            vertical
                                .map_or((top, bottom), |(y0, y1)| (y0.min(top), y1.max(bottom))),
                        );
                    }
                }
                advance += word_advance;
            }
            if measurer.cancellation_requested() {
                break;
            }
            if let Some((mut min, mut max)) = row_bounds {
                min -= advance / 2.0;
                max -= advance / 2.0;
                // A uniform row can use the host's complete centered-text bbox directly.
                if let Some((_, kind)) = row.first()
                    && row.iter().all(|(_, next)| next == kind)
                {
                    let text = row
                        .iter()
                        .map(|(word, _)| word.as_str())
                        .collect::<Vec<_>>()
                        .join(" ");
                    let face = merman_render_core::text::inline_html::svg_markdown_word_style(
                        style, *kind,
                    );
                    let (left, right) = measurer.measure_svg_text_bbox_x(&text, &face);
                    if left.is_finite() && right.is_finite() && left + right > 0.0 {
                        min = -left;
                        max = right;
                    }
                }
                horizontal =
                    Some(horizontal.map_or((min, max), |(x0, x1)| (x0.min(min), x1.max(max))));
            }
        }
        let (min_x, max_x) = horizontal.unwrap_or_default();
        let (min_y, max_y) = vertical.unwrap_or_default();
        Bounds {
            min_x,
            max_x,
            min_y,
            max_y,
        }
    }
}

fn note_dimensions(
    text: &str,
    measurer: &dyn TextMeasurer,
    text_style: &TextStyle,
    wrap_mode: WrapMode,
    padding: f64,
    mermaid_config: Option<&merman_model::presentation::PresentationConfig>,
    math_renderer: Option<&(dyn MathRenderer + Send + Sync)>,
) -> (f64, f64, merman_render_core::text::TextMetrics) {
    let p = padding.max(0.0);
    let label = decode_entities_minimal(text);
    let math_metrics = mermaid_config.and_then(|config| {
        class_math_label_metrics(&label, measurer, text_style, None, config, math_renderer)
    });
    let m = if let Some(metrics) = math_metrics {
        metrics
    } else if matches!(wrap_mode, WrapMode::HtmlLike) {
        mermaid_config
            .map(|config| class_html_measure_note_metrics(measurer, text_style, text, config))
            .unwrap_or_else(|| measurer.measure_wrapped(&label, text_style, None, wrap_mode))
    } else {
        ClassSvgNoteLabel::new(&label).metrics(measurer, text_style)
    };
    (m.width + p * 2.0, m.height + p * 2.0, m)
}

fn label_metrics(
    text: &str,
    measurer: &dyn TextMeasurer,
    text_style: &TextStyle,
    wrap_mode: WrapMode,
    mermaid_config: &merman_model::presentation::PresentationConfig,
    math_renderer: Option<&(dyn MathRenderer + Send + Sync)>,
) -> (f64, f64) {
    if text.trim().is_empty() {
        return (0.0, 0.0);
    }
    let t = decode_entities_minimal(text);
    let m = class_math_label_metrics(
        &t,
        measurer,
        text_style,
        None,
        mermaid_config,
        math_renderer,
    )
    .unwrap_or_else(|| measurer.measure_wrapped(&t, text_style, None, wrap_mode));
    (m.width.max(0.0), m.height.max(0.0))
}

pub(crate) fn class_plain_html_fragment(
    text: &str,
    mermaid_config: &merman_model::presentation::PresentationConfig,
) -> String {
    // Reuse createText's non-Markdown HTML projection. The sanitized model still contains
    // serialized entities; the XHTML parser owns their single decoding step.
    let html = merman_render_core::text::create_text_html::flowchart_label_html_source(
        text,
        "text",
        mermaid_config,
    );
    merman_markup::sanitize::sanitize_xhtml(&html, mermaid_config.as_config())
}

fn plain_label_metrics(
    text: &str,
    measurer: &dyn TextMeasurer,
    text_style: &TextStyle,
    wrap_mode: WrapMode,
    mermaid_config: &merman_model::presentation::PresentationConfig,
    math_renderer: Option<&(dyn MathRenderer + Send + Sync)>,
) -> (f64, f64) {
    if !matches!(wrap_mode, WrapMode::HtmlLike) || text.trim().is_empty() {
        return label_metrics(text, measurer, text_style, wrap_mode, mermaid_config, None);
    }
    let decoded = decode_entities_minimal(text);
    let metrics = class_math_label_metrics(
        &decoded,
        measurer,
        text_style,
        None,
        mermaid_config,
        math_renderer,
    )
    .unwrap_or_else(|| {
        let xhtml = class_plain_html_fragment(text, mermaid_config);
        measure_unwrapped_xhtml_label_fragment(measurer, &xhtml, text_style, text_style.font_size)
    });
    (metrics.width.max(0.0), metrics.height.max(0.0))
}

fn prepare_edge_title(
    text: &str,
    measurer: &dyn TextMeasurer,
    text_style: &TextStyle,
    wrap_mode: WrapMode,
    mermaid_config: &merman_model::presentation::PresentationConfig,
    math_renderer: Option<&(dyn MathRenderer + Send + Sync)>,
) -> (f64, f64, Option<ClassPreparedSvgEdgeLabel>) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return (0.0, 0.0, None);
    }

    let label = decode_entities_minimal(text);
    if let Some(metrics) = class_math_label_metrics(
        &label,
        measurer,
        text_style,
        Some(MERMAID_CREATE_TEXT_DEFAULT_WIDTH_PX),
        mermaid_config,
        math_renderer,
    ) {
        return (metrics.width.max(0.0), metrics.height.max(0.0), None);
    }
    if matches!(wrap_mode, WrapMode::HtmlLike)
        || merman_render_core::math::contains_delimited_math(label.trim())
    {
        let metrics = class_html_measure_label_metrics(
            measurer,
            text_style,
            &label,
            MERMAID_CREATE_TEXT_DEFAULT_WIDTH_PX as i64,
            "",
        );
        return (metrics.width.max(0.0), metrics.height.max(0.0), None);
    }

    let prepared = ClassSvgLabel::edge(label.trim(), measurer, text_style);
    let text_bounds = prepared.centered_bounds(measurer, text_style);
    (
        (text_bounds.max_x - text_bounds.min_x).max(0.0) + 2.0 * CLASS_SVG_EDGE_LABEL_PADDING_PX,
        (text_bounds.max_y - text_bounds.min_y).max(0.0) + 2.0 * CLASS_SVG_EDGE_LABEL_PADDING_PX,
        Some(ClassPreparedSvgEdgeLabel {
            label: prepared,
            text_bounds,
            _retained_reservation: None,
        }),
    )
}

fn class_layout_parent<'a>(model: &ClassDiagramModel, parent: Option<&'a str>) -> Option<&'a str> {
    let parent = parent?;
    if model.namespace(parent).is_some() {
        Some(parent)
    } else {
        let trimmed = parent.trim();
        (!trimmed.is_empty() && model.namespace(trimmed).is_some()).then_some(trimmed)
    }
}

fn class_namespace_layout_parent<'a>(model: &'a ClassDiagramModel, id: &str) -> Option<&'a str> {
    class_layout_parent(
        model,
        model
            .namespace(id)
            .and_then(|ns| ns.namespace.parent.as_deref()),
    )
}

fn validate_class_namespace_hierarchy(
    model: &ClassDiagramModel,
    shared_ids: bool,
    namespace_layout_ids: &ClassNamespaceLayoutIds,
) -> Result<()> {
    const UNVISITED: u8 = 0;
    const VISITING: u8 = 1;
    const COMPLETE: u8 = 2;

    // Every parent target is a namespace layout key; other graph IDs cannot close a parent cycle
    // unless a direct malformed model aliases a class payload ID onto an unremapped namespace.
    let ids = model
        .namespaces()
        .map(|(id, _)| namespace_layout_ids.layout_id(id))
        .collect::<Vec<_>>();
    let index_by_id = ids
        .iter()
        .copied()
        .enumerate()
        .map(|(index, id)| (id, index))
        .collect::<FxHashMap<_, _>>();
    let mut parents = vec![None; ids.len()];
    for (key, namespace) in model.namespaces() {
        let semantic_id = if shared_ids {
            namespace.namespace.id.as_str()
        } else {
            key
        };
        let layout_id = namespace_layout_ids.layout_id(semantic_id);
        if let Some(&index) = index_by_id.get(layout_id) {
            parents[index] = class_namespace_layout_parent(model, semantic_id)
                .map(|parent| namespace_layout_ids.layout_id(parent))
                .and_then(|parent| index_by_id.get(parent).copied());
        }
    }
    // Graphlib's shared ID space lets later leaf declarations replace a namespace parent.
    if shared_ids {
        for (id, parent) in model
            .classes()
            .map(|(_, class)| (class.node.id.as_str(), class.parent))
            .chain(model.notes().map(|note| (note.id, note.parent)))
        {
            if let Some(&index) = index_by_id.get(id)
                && let Some(parent) = class_layout_parent(model, parent)
                    .map(|parent| namespace_layout_ids.layout_id(parent))
            {
                parents[index] = index_by_id.get(parent).copied();
            }
        }
    }
    let mut state = vec![UNVISITED; ids.len()];
    let mut depth = vec![0_usize; ids.len()];

    for start in 0..ids.len() {
        if state[start] == COMPLETE {
            continue;
        }

        let mut path = Vec::new();
        let mut current = Some(start);
        let inherited_depth = loop {
            let Some(index) = current else {
                break None;
            };
            match state[index] {
                UNVISITED => {
                    state[index] = VISITING;
                    path.push(index);
                    current = parents[index];
                }
                VISITING => {
                    return Err(Error::InvalidModel {
                        message: format!("class namespace parent cycle involving {}", ids[index]),
                    });
                }
                COMPLETE => break Some(depth[index].saturating_add(1)),
                _ => unreachable!("Class namespace traversal state is internal"),
            }
        };

        let mut next_depth = inherited_depth.unwrap_or(0);
        for index in path.into_iter().rev() {
            if next_depth > merman_model::MAX_DIAGRAM_NESTING_DEPTH {
                return Err(Error::InvalidModel {
                    message: format!(
                        "class namespace nesting depth exceeds {} at {}",
                        merman_model::MAX_DIAGRAM_NESTING_DEPTH,
                        ids[index]
                    ),
                });
            }
            depth[index] = next_depth;
            state[index] = COMPLETE;
            next_depth = next_depth.saturating_add(1);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod class_svg_terminal_title_rows;
