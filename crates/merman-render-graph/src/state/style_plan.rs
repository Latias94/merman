use indexmap::IndexMap;
use merman_model::OperationPhase;
use merman_model::families::state::{
    StateDiagramRenderEdge, StateDiagramRenderModel, StateDiagramRenderNode, StateRecord,
};
use merman_model::presentation::PresentationConfig;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use merman_render_core::Result;
use merman_render_core::layout_backend::GraphLayoutBackend;
use merman_render_core::mermaid_style::{
    CssFontSizeContext, ParsedStyleDeclaration, is_label_style_key, is_safe_css_font_family_value,
    is_supported_css_font_style_value, is_supported_css_font_weight_value, parse_style_declaration,
    visit_parsed_style_declarations,
};
use merman_render_core::resources::{OperationWorkError, OperationWorkMeter};
use merman_render_core::text::{FontStyle, TextMeasurer, TextMetrics, TextStyle, WrapMode};
use merman_theme_contract::v2::{Color, FamilyTheme};

use super::{
    StateCompatibilityPlan, StateContainment, StateNodeKind,
    containment::{allocation_failed, buffer},
};

/// One source-resolved font decision shared by State measurement and SVG emission.
#[derive(Debug, Clone)]
pub struct ResolvedLabelTypography {
    text_style: TextStyle,
    svg_inline_weight: bool,
    svg_inline_style: bool,
}

impl ResolvedLabelTypography {
    pub(crate) fn new(text_style: TextStyle) -> Self {
        Self {
            text_style,
            svg_inline_weight: false,
            svg_inline_style: false,
        }
    }

    pub const fn text_style(&self) -> &TextStyle {
        &self.text_style
    }

    fn apply_font_family(&mut self, stack: merman_render_core::text::ParsedCssFontStack) {
        self.text_style.font_family = Some(stack.as_css());
    }

    fn apply_font_weight(&mut self, value: u16) {
        self.text_style.font_weight = Some(value.to_string());
        self.svg_inline_weight = true;
    }

    fn apply_font_style(&mut self, value: FontStyle) {
        self.text_style.font_style = Some(value.id().to_string());
        self.svg_inline_style = true;
    }

    fn canonicalize_emission(&mut self, out: &mut IndexMap<String, EmittedDeclaration>) {
        self.svg_inline_weight |= out.contains_key("font-weight");
        self.svg_inline_style |= out.contains_key("font-style");
        if out.contains_key("font-family")
            && let Some(family) = self.text_style.font_family.as_deref()
        {
            insert_emitted(out, "font-family", family);
        }
        if out.contains_key("font-size") {
            insert_emitted(out, "font-size", format!("{}px", self.text_style.font_size));
        }
        if out.contains_key("font-weight")
            && let Some(weight) = self.text_style.font_weight.as_deref()
        {
            insert_emitted(out, "font-weight", weight);
        }
        if out.contains_key("font-style")
            && let Some(font_style) = self.text_style.font_style.as_deref()
        {
            insert_emitted(out, "font-style", font_style);
        }
        out.shift_remove("letter-spacing");
        out.shift_remove("word-spacing");
    }

    pub(super) fn svg_measurer<'a>(
        &'a self,
        inner: &'a dyn TextMeasurer,
        wrap_mode: WrapMode,
    ) -> StateLabelMeasurer<'a> {
        StateLabelMeasurer {
            inner,
            typography: (wrap_mode != WrapMode::HtmlLike
                && (self.svg_inline_weight || self.svg_inline_style))
                .then_some(self),
        }
    }
}

/// Inner inline declarations override the SVG Markdown word's presentation attributes.
pub(super) struct StateLabelMeasurer<'a> {
    inner: &'a dyn TextMeasurer,
    typography: Option<&'a ResolvedLabelTypography>,
}

impl StateLabelMeasurer<'_> {
    pub(super) fn as_measurer(&self) -> &dyn TextMeasurer {
        if self.typography.is_some() {
            self
        } else {
            self.inner
        }
    }

    fn final_style(&self, style: &TextStyle) -> TextStyle {
        let mut style = style.clone();
        if let Some(typography) = self.typography {
            if typography.svg_inline_weight {
                style.font_weight = typography.text_style.font_weight.clone();
            }
            if typography.svg_inline_style {
                style.font_style = typography.text_style.font_style.clone();
            }
        }
        style
    }
}

impl TextMeasurer for StateLabelMeasurer<'_> {
    fn cancellation_requested(&self) -> bool {
        self.inner.cancellation_requested()
    }

    fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
        self.inner.measure(text, &self.final_style(style))
    }

    fn measure_wrapped(
        &self,
        text: &str,
        style: &TextStyle,
        max_width: Option<f64>,
        wrap_mode: WrapMode,
    ) -> TextMetrics {
        self.inner
            .measure_wrapped(text, &self.final_style(style), max_width, wrap_mode)
    }

    fn measure_svg_text_computed_length_px(&self, text: &str, style: &TextStyle) -> f64 {
        self.inner
            .measure_svg_text_computed_length_px(text, &self.final_style(style))
    }

    fn measure_svg_text_bbox_x(&self, text: &str, style: &TextStyle) -> (f64, f64) {
        self.inner
            .measure_svg_text_bbox_x(text, &self.final_style(style))
    }

    fn measure_svg_tspan_text_bbox_height_px(&self, text: &str, style: &TextStyle) -> f64 {
        self.inner
            .measure_svg_tspan_text_bbox_height_px(text, &self.final_style(style))
    }

    fn measure_svg_create_text_bbox_y_offset_px(&self, text: &str, style: &TextStyle) -> f64 {
        self.inner
            .measure_svg_create_text_bbox_y_offset_px(text, &self.final_style(style))
    }
}

#[derive(Debug, Clone)]
pub(crate) struct StateCssDeclaration {
    pub(crate) property: String,
    pub(crate) source_name: String,
    pub(crate) value: String,
}

impl StateCssDeclaration {
    fn from_source(declaration: &ParsedStyleDeclaration<'_>) -> Self {
        Self {
            property: declaration.property().to_owned(),
            source_name: declaration.property_css().to_owned(),
            value: declaration.value().to_owned(),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct StateClassStylePlan {
    id: String,
    styles: Vec<StateCssDeclaration>,
    text_styles: Vec<StateCssDeclaration>,
}

impl StateClassStylePlan {
    pub(crate) fn id(&self) -> &str {
        &self.id
    }
    pub(crate) fn styles(&self) -> &[StateCssDeclaration] {
        &self.styles
    }
    pub(crate) fn text_styles(&self) -> &[StateCssDeclaration] {
        &self.text_styles
    }
}

#[derive(Debug, Clone)]
pub struct StateNodeStylePlan {
    shape_style_attr: String,
    fill_path_style_attr: String,
    stroke_path_style_attr: String,
    special_state_inner_fill_path_style_attr: String,
    special_state_inner_stroke_path_style_attr: String,
    label_style_attr: String,
    div_style_prefix: String,
    fill_override: Option<String>,
    fill_opacity: Option<f64>,
    composite_opacity_style_attr: String,
    has_label_ink: bool,
    stroke_override: Option<String>,
    stroke_width_override: Option<f64>,
    radius_override: Option<f64>,
    composite_outer_radius_override: Option<f64>,
    padding_override: Option<f64>,
    cluster_label_typography: Option<ResolvedLabelTypography>,
    label_typography: ResolvedLabelTypography,
}

impl StateNodeStylePlan {
    pub(crate) fn shape_style_attr(&self) -> &str {
        &self.shape_style_attr
    }

    pub(crate) fn fill_path_style_attr(&self) -> &str {
        &self.fill_path_style_attr
    }

    pub(crate) fn stroke_path_style_attr(&self) -> &str {
        &self.stroke_path_style_attr
    }

    pub(crate) fn special_state_inner_fill_path_style_attr(&self) -> &str {
        &self.special_state_inner_fill_path_style_attr
    }

    pub(crate) fn special_state_inner_stroke_path_style_attr(&self) -> &str {
        &self.special_state_inner_stroke_path_style_attr
    }

    pub(crate) fn label_style_attr(&self) -> &str {
        &self.label_style_attr
    }

    pub(crate) fn div_style_prefix(&self) -> &str {
        &self.div_style_prefix
    }

    pub(crate) fn fill_override(&self) -> Option<&str> {
        self.fill_override.as_deref()
    }

    pub(crate) const fn fill_opacity(&self) -> Option<f64> {
        self.fill_opacity
    }

    pub(crate) fn composite_opacity_style_attr(&self) -> &str {
        &self.composite_opacity_style_attr
    }

    pub(crate) const fn has_label_ink(&self) -> bool {
        self.has_label_ink
    }

    pub(crate) fn stroke_override(&self) -> Option<&str> {
        self.stroke_override.as_deref()
    }

    pub(crate) const fn stroke_width_override(&self) -> Option<f64> {
        self.stroke_width_override
    }

    pub const fn radius_override(&self) -> Option<f64> {
        self.radius_override
    }

    pub const fn composite_outer_radius_override(&self) -> Option<f64> {
        self.composite_outer_radius_override
    }

    pub const fn padding_override(&self) -> Option<f64> {
        self.padding_override
    }

    pub(crate) const fn text_style(&self) -> &TextStyle {
        self.label_typography.text_style()
    }

    pub(crate) const fn resolved_label_typography(&self) -> &ResolvedLabelTypography {
        &self.label_typography
    }

    pub const fn resolved_cluster_label_typography(&self) -> &ResolvedLabelTypography {
        match &self.cluster_label_typography {
            Some(typography) => typography,
            None => &self.label_typography,
        }
    }
}

#[derive(Debug, Default, Clone)]
struct StateSvgPrefixTrie {
    children: HashMap<(usize, u8), usize>,
    terminal: HashSet<usize>,
}

impl StateSvgPrefixTrie {
    fn insert(
        &mut self,
        prefix: &str,
        meter: &OperationWorkMeter,
    ) -> std::result::Result<(), OperationWorkError> {
        meter.charge_emit_work(prefix.len())?;
        let mut node = 0;
        for (index, &byte) in prefix.as_bytes().iter().enumerate() {
            if index.is_multiple_of(1024) {
                meter.checkpoint(OperationPhase::Emit)?;
            }
            let next = self.children.len() + 1;
            node = *self.children.entry((node, byte)).or_insert(next);
        }
        self.terminal.insert(node);
        Ok(())
    }

    fn is_hidden(&self, id: &str) -> bool {
        let mut node = 0;
        let mut rest = id.as_bytes();
        while let Some((&byte, suffix)) = rest.split_first() {
            if rest.starts_with(b"----") && self.terminal.contains(&node) {
                return true;
            }
            let Some(&next) = self.children.get(&(node, byte)) else {
                return false;
            };
            node = next;
            rest = suffix;
        }
        self.terminal.contains(&node)
    }
}

#[derive(Debug, Clone)]
pub(super) struct StateSvgVisibility {
    hidden_prefixes: StateSvgPrefixTrie,
    shadowed_self_loop_edges: HashSet<String>,
}

impl StateSvgVisibility {
    pub(super) fn is_hidden(&self, id: &str) -> bool {
        self.hidden_prefixes.is_hidden(id)
    }

    pub(super) fn is_shadowed_self_loop_edge(&self, id: &str) -> bool {
        self.shadowed_self_loop_edges.contains(id)
    }
}

#[derive(Debug, Clone)]
pub struct StateStylePlan {
    compatibility: StateCompatibilityPlan,
    #[cfg(feature = "layout-shoal")]
    pub(crate) transition_canvas: Option<Color>,
    base_label_typography: ResolvedLabelTypography,
    title_text_style: TextStyle,
    title_style_attr: String,
    classes: Arc<IndexMap<String, StateClassStylePlan>>,
    nodes: Arc<HashMap<String, Arc<StateNodeStylePlan>>>,
    containment: Option<Arc<StateContainment>>,
    uses_dagre: bool,
    svg_visibility: OnceLock<std::result::Result<StateSvgVisibility, OperationWorkError>>,
}

impl StateStylePlan {
    /// Resolves Mermaid styling using the facade's selected layout backend.
    pub fn resolve_classic(
        model: &StateDiagramRenderModel,
        config: &serde_json::Value,
        uses_dagre: bool,
    ) -> Self {
        Self::prepare(
            model,
            StateCompatibilityPlan::from_value(config),
            if uses_dagre {
                GraphLayoutBackend::Dagre
            } else {
                GraphLayoutBackend::Native
            },
            None,
            None,
            None,
        )
        .expect("allocate State styles")
    }

    pub fn resolve(
        model: &StateDiagramRenderModel,
        config: &PresentationConfig,
        uses_dagre: bool,
        native: Option<&FamilyTheme>,
        background: Option<Color>,
    ) -> Self {
        Self::resolve_for_layout(
            model,
            config,
            if uses_dagre {
                GraphLayoutBackend::Dagre
            } else {
                GraphLayoutBackend::Native
            },
            native,
            background,
            None,
        )
        .expect("allocate State styles")
    }

    pub(super) fn resolve_for_layout(
        model: &StateDiagramRenderModel,
        config: &PresentationConfig,
        backend: GraphLayoutBackend,
        native: Option<&FamilyTheme>,
        background: Option<Color>,
        work: Option<&OperationWorkMeter>,
    ) -> Result<Self> {
        let compatibility = match native {
            Some(native) => StateCompatibilityPlan::from_native(native, config, background),
            None => StateCompatibilityPlan::from_config(config),
        };
        #[cfg(feature = "layout-shoal")]
        let transition_canvas = {
            let root = merman_render_core::config::ResolvedRootConfig::from_presentation(config);
            let custom_edge_ink = root.explicit().transition_or_line_color();
            let custom_css = root.has_non_blank_theme_css();
            (!custom_edge_ink && !custom_css).then(|| {
                background
                    .or_else(|| {
                        merman_render_core::theme_svg::edge_label_background::literal_fill(
                            &compatibility.background,
                        )
                    })
                    .unwrap_or(merman_theme_contract::v2::Color::TRANSPARENT)
            })
        };
        let containment = work
            .map(|meter| {
                StateContainment::build(
                    model,
                    backend == GraphLayoutBackend::Shoal,
                    meter,
                    OperationPhase::Layout,
                )
                .map(Arc::new)
            })
            .transpose()?;
        Ok(Self {
            #[cfg(feature = "layout-shoal")]
            transition_canvas,
            ..Self::prepare(model, compatibility, backend, native, containment, work)?
        })
    }

    fn prepare(
        model: &StateDiagramRenderModel,
        compatibility: StateCompatibilityPlan,
        backend: GraphLayoutBackend,
        native: Option<&FamilyTheme>,
        containment: Option<Arc<StateContainment>>,
        work: Option<&OperationWorkMeter>,
    ) -> Result<Self> {
        let charge = |units| {
            if let Some(work) = work {
                work.charge(units)?;
            }
            Ok(())
        };
        let base = TextStyle {
            font_family: Some(compatibility.font_family_css.clone()),
            font_size: merman_render_core::number_format::canonicalize_number(
                compatibility.font_size_px,
            ),
            font_weight: compatibility.native_label_weight.clone(),
            font_style: None,
        };
        let mut title_text_style =
            compatibility
                .native_title
                .clone()
                .unwrap_or_else(|| TextStyle {
                    font_size: 18.0,
                    ..base.clone()
                });
        title_text_style.font_size =
            merman_render_core::number_format::canonicalize_number(title_text_style.font_size);
        let title_style_attr = native.map_or_else(String::new, |theme| {
            let size =
                merman_render_core::number_format::canonical_number(title_text_style.font_size);
            let family = title_text_style
                .font_family
                .as_deref()
                .unwrap_or("sans-serif");
            let weight = title_text_style.font_weight.as_deref().unwrap_or("normal");
            format!(
                "font-family:{family};font-size:{size}px;font-weight:{weight};fill:{}",
                theme.roles.text_title
            )
        });
        fn parse_declarations<'a>(
            raw: &'a [String],
            charge: impl Fn(usize) -> Result<()>,
        ) -> Result<(Vec<ParsedStyleDeclaration<'a>>, Vec<StateCssDeclaration>)> {
            charge(raw.len())?;
            let mut parsed = buffer(raw.len())?;
            let mut emitted = buffer(raw.len())?;
            for css in raw {
                charge(css.len().max(1))?;
                if let Some(declaration) = parse_style_declaration(css) {
                    emitted.push(StateCssDeclaration::from_source(&declaration));
                    parsed.push(declaration);
                }
            }
            Ok((parsed, emitted))
        }
        let mut classes = IndexMap::new();
        classes
            .try_reserve(model.style_classes.len())
            .map_err(|_| allocation_failed())?;
        let mut parsed = buffer(model.style_classes.len())?;
        for (key, class) in &model.style_classes {
            charge(key.len().max(1))?;
            charge(class.id.len())?;
            let (parsed_styles, styles) = parse_declarations(&class.styles, charge)?;
            let (parsed_text, text_styles) = parse_declarations(&class.text_styles, charge)?;
            parsed.push(ParsedStateClass {
                styles: parsed_styles,
                text_styles: parsed_text,
            });
            classes.insert(
                key.clone(),
                StateClassStylePlan {
                    id: class.id.clone(),
                    styles,
                    text_styles,
                },
            );
        }
        let structural = model.style_classes.get_index_of("node");
        let ordinal_palette = native.is_some_and(|theme| theme.node_ordinal_palette);
        let mut matched = Vec::new();
        let mut plain_rect: Option<Arc<StateNodeStylePlan>> = None;
        let mut nodes = HashMap::new();
        nodes
            .try_reserve(model.nodes.len())
            .map_err(|_| allocation_failed())?;
        for (ordinal, node) in model.nodes.iter().enumerate() {
            charge(node.id.len().max(1))?;
            charge(node.css_classes.len())?;
            matched.clear();
            let rect = node.shape == "rect" && !super::state_node_is_effective_group(node);
            let structural = structural.filter(|_| rect);
            let mut already_structural = false;
            for id in node.css_classes.split_whitespace() {
                if let Some(index) = model.style_classes.get_index_of(id) {
                    matched.try_reserve(1).map_err(|_| allocation_failed())?;
                    let is_structural = Some(index) == structural;
                    already_structural |= is_structural;
                    matched.push((index, is_structural));
                }
            }
            if let Some(index) = structural {
                if !already_structural {
                    matched.try_reserve(1).map_err(|_| allocation_failed())?;
                    matched.push((index, true));
                }
                if matched.len() > 1 {
                    let sort_work = matched
                        .len()
                        .checked_mul(4 * (matched.len().ilog2() as usize + 1))
                        .ok_or_else(|| {
                            work.map_or_else(allocation_failed, |meter| {
                                meter.arithmetic_overflow().into()
                            })
                        })?;
                    charge(sort_work)?;
                    matched.sort_unstable_by_key(|(index, _)| *index);
                }
            }
            let cacheable = !ordinal_palette
                && rect
                && StateNodeKind::from_node(node) == StateNodeKind::Ordinary
                && matched.iter().all(|(_, structural)| *structural)
                && matched.len() <= 1
                && node.css_styles.is_empty()
                && node.label_style.is_empty();
            let plan = if let (true, Some(plan)) = (cacheable, &plain_rect) {
                Arc::clone(plan)
            } else {
                let plan = Arc::new(prepare_node(
                    node,
                    matched
                        .iter()
                        .map(|&(index, structural)| (structural, &parsed[index])),
                    &base,
                    &compatibility,
                    native,
                    backend,
                    ordinal,
                    charge,
                )?);
                if cacheable {
                    plain_rect = Some(Arc::clone(&plan));
                }
                plan
            };
            nodes.insert(node.id.clone(), plan);
        }
        Ok(Self {
            compatibility,
            #[cfg(feature = "layout-shoal")]
            transition_canvas: None,
            base_label_typography: ResolvedLabelTypography::new(base),
            title_text_style,
            title_style_attr,
            classes: Arc::new(classes),
            nodes: Arc::new(nodes),
            containment,
            uses_dagre: backend == GraphLayoutBackend::Dagre,
            svg_visibility: OnceLock::new(),
        })
    }

    pub const fn compatibility(&self) -> &StateCompatibilityPlan {
        &self.compatibility
    }
    pub(crate) const fn uses_structured_typography(&self) -> bool {
        self.compatibility.native_title.is_some()
    }
    pub(crate) const fn base_text_style(&self) -> &TextStyle {
        self.base_label_typography.text_style()
    }
    pub(crate) const fn base_label_typography(&self) -> &ResolvedLabelTypography {
        &self.base_label_typography
    }
    pub const fn transition_label_typography(&self) -> &ResolvedLabelTypography {
        &self.base_label_typography
    }
    pub const fn composite_label_typography(&self) -> &ResolvedLabelTypography {
        &self.base_label_typography
    }
    pub(crate) const fn title_text_style(&self) -> &TextStyle {
        &self.title_text_style
    }
    pub(crate) fn title_style_attr(&self) -> &str {
        &self.title_style_attr
    }
    pub(crate) fn classes(&self) -> impl Iterator<Item = &StateClassStylePlan> {
        self.classes.values()
    }
    pub fn node(&self, id: &str) -> Option<&StateNodeStylePlan> {
        self.nodes.get(id).map(Arc::as_ref)
    }

    #[doc(hidden)]
    #[cfg(feature = "layout-shoal")]
    pub fn node_stroke_outset(&self, node: &StateDiagramRenderNode) -> f64 {
        let compatibility = self.compatibility();
        let width = self
            .node(&node.id)
            .and_then(StateNodeStylePlan::stroke_width_override)
            .unwrap_or_else(|| {
                compatibility
                    .node_shape_surface(node, StateNodeKind::from_node(node))
                    .map_or(0.0, |surface| {
                        compatibility.terminal_stroke_width_value(surface)
                    })
            });
        width / 2.0
    }
    #[doc(hidden)]
    pub fn containment(&self) -> Option<&StateContainment> {
        self.containment.as_deref()
    }
    pub(super) fn for_svg(&self) -> Self {
        Self {
            compatibility: self.compatibility.clone(),
            #[cfg(feature = "layout-shoal")]
            transition_canvas: self.transition_canvas,
            base_label_typography: self.base_label_typography.clone(),
            title_text_style: self.title_text_style.clone(),
            title_style_attr: self.title_style_attr.clone(),
            classes: Arc::clone(&self.classes),
            nodes: Arc::clone(&self.nodes),
            containment: self.containment.clone(),
            uses_dagre: self.uses_dagre,
            svg_visibility: OnceLock::new(),
        }
    }

    pub(super) fn svg_visibility(
        &self,
        states: &HashMap<String, StateRecord>,
        edges: &[StateDiagramRenderEdge],
        meter: &OperationWorkMeter,
    ) -> std::result::Result<&StateSvgVisibility, OperationWorkError> {
        self.svg_visibility
            .get_or_init(|| build_svg_visibility(states, edges, self.uses_dagre, meter))
            .as_ref()
            .map_err(Clone::clone)
    }
}

struct ParsedStateClass<'a> {
    styles: Vec<ParsedStyleDeclaration<'a>>,
    text_styles: Vec<ParsedStyleDeclaration<'a>>,
}

fn source_compositing_property(property: &str) -> &str {
    // Normalize known browser aliases for ownership and winner selection only;
    // EmittedDeclaration retains the authored CSS property spelling.
    match property {
        "-webkit-opacity" => "opacity",
        "-webkit-filter" => "filter",
        _ => property,
    }
}

#[allow(clippy::too_many_arguments)]
fn prepare_node<'a, 'model: 'a>(
    node: &StateDiagramRenderNode,
    classes: impl Iterator<Item = (bool, &'a ParsedStateClass<'model>)>,
    base: &TextStyle,
    compatibility: &StateCompatibilityPlan,
    native: Option<&FamilyTheme>,
    backend: GraphLayoutBackend,
    ordinal: usize,
    charge: impl Fn(usize) -> Result<()>,
) -> Result<StateNodeStylePlan> {
    let kind = StateNodeKind::from_node(node);
    let surface = compatibility.node_shape_surface(node, kind);
    let composite = kind == StateNodeKind::Composite;
    let native_composite = (native.is_some() || backend == GraphLayoutBackend::Shoal)
        && composite
        && node.shape != "divider";
    let native_composite_fill = native_composite && compatibility.is_hand_drawn();
    let classic_body =
        kind == StateNodeKind::Ordinary && node.shape == "rect" && compatibility.is_classic();
    let mut shape = IndexMap::new();
    let mut label = IndexMap::new();
    let mut typography = ResolvedLabelTypography::new(base.clone());
    let mut group_typography = (super::config::state_node_is_effective_group(node) && !composite)
        .then(|| typography.clone());
    let mut source_fill = false;
    let mut source_stroke = false;
    let mut fill_override = None;
    let mut stroke_override = None;
    let mut stroke_width_override = None;
    let mut radius_override = None;
    let mut padding_override = None;

    let mut apply = |declaration: &ParsedStyleDeclaration<'_>, origin: SourceStyle| {
        let property = declaration.property();
        if composite
            && !matches!(
                origin,
                SourceStyle::AssignedClass | SourceStyle::AssignedText
            )
            && !(native_composite && origin == SourceStyle::Inline)
        {
            return;
        }
        if origin.is_label(property, compatibility) {
            if let Some(group) = &mut group_typography
                && matches!(
                    origin,
                    SourceStyle::AssignedClass | SourceStyle::AssignedText
                )
            {
                apply_source_text_property(declaration, base, group, false);
            }
            if apply_source_text_property(
                declaration,
                base,
                &mut typography,
                origin == SourceStyle::StructuralText,
            ) {
                if matches!(property, "color" | "fill") {
                    label.shift_remove(if property == "fill" { "color" } else { "fill" });
                }
                label.insert(
                    property.to_owned(),
                    EmittedDeclaration::from_source(declaration),
                );
            }
        } else if origin.can_style_shape(property, compatibility)
            && surface.is_none_or(|surface| {
                compatibility.source_shape_property_reaches(surface, property)
                    || native_composite_fill
                        && matches!(property, "fill" | "opacity" | "fill-opacity")
            })
        {
            source_fill |= property == "fill";
            source_stroke |= property == "stroke";
            if (classic_body && source_compositing_property(property) == "filter")
                || apply_source_shape_property(
                    declaration,
                    &mut fill_override,
                    &mut stroke_override,
                    &mut stroke_width_override,
                    &mut radius_override,
                    &mut padding_override,
                )
            {
                shape.insert(
                    source_compositing_property(property).to_owned(),
                    EmittedDeclaration::from_source(declaration),
                );
            }
        }
    };
    for (structural, class) in classes {
        for declaration in &class.styles {
            charge(declaration.source_value().len().max(1))?;
            apply(
                declaration,
                if structural {
                    SourceStyle::StructuralShape
                } else {
                    SourceStyle::AssignedClass
                },
            );
        }
        for declaration in &class.text_styles {
            charge(declaration.source_value().len().max(1))?;
            apply(
                declaration,
                if structural {
                    SourceStyle::StructuralText
                } else {
                    SourceStyle::AssignedText
                },
            );
        }
    }
    for style in node
        .css_styles
        .iter()
        .map(String::as_str)
        .chain(std::iter::once(node.label_style.as_str()))
    {
        charge(style.len())?;
        visit_parsed_style_declarations(style, |declaration| {
            apply(&declaration, SourceStyle::Inline);
        });
    }
    if kind == StateNodeKind::Ordinary
        && let Some(palette) = native
            .filter(|theme| theme.node_ordinal_palette)
            .map(|theme| &theme.data)
    {
        if !source_fill {
            let fill = palette.fill(ordinal).to_string();
            insert_emitted(&mut shape, "fill", &fill);
            fill_override = Some(fill);
            if !label.contains_key("color") && !label.contains_key("fill") {
                let ink = palette.fill_ink(ordinal).to_string();
                insert_emitted(&mut label, "color", ink);
            }
        }
        if !source_stroke {
            let stroke = palette.ink(ordinal).to_string();
            insert_emitted(&mut shape, "stroke", &stroke);
            stroke_override = Some(stroke);
        }
    }
    typography.canonicalize_emission(&mut label);
    let composite_outer_radius_override =
        radius_override.or_else(|| native.map(|theme| theme.form.container_radius));
    let radius_override = radius_override.or_else(|| native.map(|theme| theme.form.radius));
    let label_style_attr = compact_style_attr(&label);
    let div_style_prefix = div_style_prefix(&label);
    let shape_style_attr = compact_style_attr(&shape);
    let fill_opacity = node_fill_opacity(&shape);
    let composite_opacity_style_attr = if native_composite {
        compact_filtered_style_attr(&shape, |property| {
            ["opacity", "-webkit-opacity", "fill-opacity"]
                .iter()
                .any(|&opacity| property.eq_ignore_ascii_case(opacity))
        })
    } else {
        String::new()
    };
    if native_composite_fill && compatibility.html_labels() {
        // The group owns opacity for both rough paths in HTML mode.
        shape.shift_remove("opacity");
    }
    Ok(StateNodeStylePlan {
        shape_style_attr,
        fill_path_style_attr: compact_split_fill_path_style_attr(&shape),
        stroke_path_style_attr: compact_split_stroke_path_style_attr(&shape),
        special_state_inner_fill_path_style_attr: compact_split_fill_path_style_attr(&shape),
        special_state_inner_stroke_path_style_attr: compact_split_stroke_path_style_attr(&shape),
        label_style_attr,
        div_style_prefix,
        fill_override,
        fill_opacity,
        composite_opacity_style_attr,
        has_label_ink: label.contains_key("color") || label.contains_key("fill"),
        stroke_override,
        stroke_width_override,
        radius_override,
        composite_outer_radius_override,
        padding_override,
        cluster_label_typography: group_typography,
        label_typography: typography,
    })
}

fn node_fill_opacity(declarations: &IndexMap<String, EmittedDeclaration>) -> Option<f64> {
    let opacity = |property| {
        let Some(declaration) = declarations.get(property) else {
            return Some(1.0);
        };
        merman_render_core::theme_svg::edge_label_background::literal_opacity(&declaration.value)
    };
    Some(opacity("opacity")? * opacity("fill-opacity")?)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SourceStyle {
    AssignedClass,
    AssignedText,
    StructuralShape,
    StructuralText,
    Inline,
}

impl SourceStyle {
    fn is_label(self, property: &str, compatibility: &StateCompatibilityPlan) -> bool {
        match self {
            Self::AssignedText => true,
            Self::StructuralText => !compatibility.html_labels() && property == "fill",
            Self::StructuralShape => {
                compatibility.html_labels()
                    && matches!(
                        property,
                        "font-family" | "font-size" | "font-weight" | "font-style"
                    )
            }
            Self::Inline | Self::AssignedClass => is_label_style_key(property),
        }
    }

    fn can_style_shape(self, property: &str, compatibility: &StateCompatibilityPlan) -> bool {
        match self {
            Self::StructuralText | Self::AssignedText => false,
            Self::StructuralShape => match property {
                "fill" | "stroke" | "stroke-width" | "stroke-dasharray" | "stroke-linecap"
                | "stroke-linejoin" | "opacity" | "fill-opacity" | "stroke-opacity" => {
                    !compatibility.html_labels() || !compatibility.is_hand_drawn()
                }
                property => {
                    compatibility.is_classic() && source_compositing_property(property) == "filter"
                }
            },
            Self::Inline | Self::AssignedClass => true,
        }
    }
}

fn build_svg_visibility(
    states: &HashMap<String, StateRecord>,
    edges: &[StateDiagramRenderEdge],
    uses_dagre: bool,
    meter: &OperationWorkMeter,
) -> std::result::Result<StateSvgVisibility, OperationWorkError> {
    meter.charge_emit_work(states.len())?;
    let mut hidden_prefixes = StateSvgPrefixTrie::default();
    for (id, state) in states {
        if let Some(note) = state.note.as_ref().filter(|note| note.position.is_none()) {
            meter.charge_emit_work(note.text.len())?;
            if !note.text.trim().is_empty() {
                hidden_prefixes.insert(id, meter)?;
            }
        } else {
            meter.checkpoint(OperationPhase::Emit)?;
        }
    }
    let mut shadowed_self_loop_edges = HashSet::new();
    if uses_dagre {
        meter.charge_emit_work(edges.len())?;
        let mut retained_endpoints = HashSet::new();
        for edge in edges.iter().rev() {
            meter.charge_emit_work(edge.start.len().saturating_add(edge.end.len()))?;
            if edge.start != edge.end {
                continue;
            }
            meter.charge_emit_work(edge.id.len().saturating_add(edge.classes.len()))?;
            if !state_edge_is_hidden(edge, &hidden_prefixes)
                && !retained_endpoints.insert(edge.start.as_str())
            {
                shadowed_self_loop_edges.insert(edge.id.clone());
            }
        }
    }
    meter.checkpoint(OperationPhase::Emit)?;
    Ok(StateSvgVisibility {
        hidden_prefixes,
        shadowed_self_loop_edges,
    })
}

fn state_edge_is_hidden(
    edge: &StateDiagramRenderEdge,
    hidden_prefixes: &StateSvgPrefixTrie,
) -> bool {
    edge.classes
        .split_whitespace()
        .any(|class| class == "note-edge")
        || hidden_prefixes.is_hidden(&edge.start)
        || hidden_prefixes.is_hidden(&edge.id)
}

fn apply_source_shape_property(
    declaration: &ParsedStyleDeclaration<'_>,
    fill: &mut Option<String>,
    stroke: &mut Option<String>,
    stroke_width: &mut Option<f64>,
    radius: &mut Option<f64>,
    padding: &mut Option<f64>,
) -> bool {
    let value = declaration.value().trim();
    match declaration.property() {
        "fill" | "stroke" => {
            if declaration.is_single_component_value()
                && (value.eq_ignore_ascii_case("none")
                    || merman_model::css_color::parse(value).is_some())
            {
                if declaration.property() == "fill" {
                    *fill = Some(value.to_string());
                } else {
                    *stroke = Some(value.to_string());
                }
                true
            } else {
                false
            }
        }
        "stroke-width" => apply_numeric_source_property(declaration, stroke_width),
        "border-radius" | "rx" | "ry" => apply_numeric_source_property(declaration, radius),
        "padding" => apply_numeric_source_property(declaration, padding),
        "opacity" | "fill-opacity" | "stroke-opacity" => {
            source_opacity_value_is_admissible(declaration)
        }
        "stroke-dasharray" | "stroke-linecap" | "stroke-linejoin" => true,
        _ => false,
    }
}

fn source_opacity_value_is_admissible(declaration: &ParsedStyleDeclaration<'_>) -> bool {
    // Variable substitution can produce one scalar from several source components.
    // Preserve that host-owned declaration without attempting to evaluate it.
    if declaration.analysis().has_dynamic_reference_function() {
        return true;
    }
    if !declaration.is_single_component_value() {
        return false;
    }
    let value = declaration.value();
    let mut parser = cssparser::Parser::new(value);
    match parser.next() {
        Ok(cssparser::Token::Number { .. } | cssparser::Token::Percentage { .. }) => {
            // Preserve the source token and CSS clamping, including negatives. Read
            // its finite f64 magnitude rather than cssparser's narrower f32 value.
            value
                .strip_suffix('%')
                .unwrap_or(value)
                .parse::<f64>()
                .is_ok_and(f64::is_finite)
        }
        Ok(cssparser::Token::Ident(keyword)) => {
            ["inherit", "initial", "unset", "revert", "revert-layer"]
                .iter()
                .any(|candidate| keyword.eq_ignore_ascii_case(candidate))
        }
        // Prepared declarations already passed structural CSS admission. Host
        // expressions retain their source ownership without being evaluated here.
        Ok(cssparser::Token::Function(_)) => true,
        _ => false,
    }
}

fn apply_numeric_source_property(
    declaration: &ParsedStyleDeclaration<'_>,
    slot: &mut Option<f64>,
) -> bool {
    match declaration.svg_number_or_px() {
        Some(value) => {
            *slot = Some(value);
            true
        }
        None => false,
    }
}

fn apply_source_text_property(
    declaration: &ParsedStyleDeclaration<'_>,
    inherited: &TextStyle,
    typography: &mut ResolvedLabelTypography,
    native_class_fill: bool,
) -> bool {
    let value = declaration.value().trim();
    match declaration.property() {
        "font-family" if is_safe_css_font_family_value(value) && !value.is_empty() => {
            if let Some(stack) = merman_render_core::text::parse_css_font_stack(value) {
                typography.apply_font_family(stack);
                true
            } else {
                false
            }
        }
        "font-size" => match declaration
            .resolve_font_size_px(CssFontSizeContext::uniform(inherited.font_size))
        {
            Some(value) => {
                typography.text_style.font_size = value;
                true
            }
            None => false,
        },
        "font-weight" if is_supported_css_font_weight_value(value) => {
            typography.apply_font_weight(resolve_source_font_weight(
                value,
                inherited.font_weight.as_deref(),
            ));
            true
        }
        "font-style" if is_supported_css_font_style_value(value) => {
            let style = match value.to_ascii_lowercase().as_str() {
                "italic" => FontStyle::Italic,
                "oblique" => FontStyle::Oblique,
                _ => FontStyle::Normal,
            };
            typography.apply_font_style(style);
            true
        }
        "color" | "fill"
            if (declaration.property() == "color" || native_class_fill)
                && declaration.is_single_component_value()
                && (merman_model::css_color::parse(value).is_some()
                    || value.eq_ignore_ascii_case("currentcolor")
                    || (native_class_fill && value.eq_ignore_ascii_case("none"))) =>
        {
            true
        }
        "fill" if native_class_fill => false,
        "font-family" | "font-weight" | "font-style" | "color" => false,
        "line-height" | "letter-spacing" | "word-spacing" | "text-transform" | "white-space"
        | "word-wrap" | "word-break" | "overflow-wrap" | "text-align" | "text-decoration"
        | "text-shadow" | "text-overflow" | "hyphens" => false,
        _ => false,
    }
}

fn resolve_source_font_weight(value: &str, inherited: Option<&str>) -> u16 {
    merman_render_core::text::resolve_css_font_weight(value, inherited_font_weight(inherited))
        .expect("font-weight was validated before resolution")
}

fn inherited_font_weight(value: Option<&str>) -> u16 {
    match value.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("bold" | "bolder") => 700,
        Some("lighter") => 300,
        Some("normal") | None => 400,
        Some(value) => value.parse::<u16>().unwrap_or(400).clamp(1, 1000),
    }
}

#[derive(Debug, Clone)]
struct EmittedDeclaration {
    property: String,
    value: String,
}

impl EmittedDeclaration {
    fn from_source(declaration: &ParsedStyleDeclaration<'_>) -> Self {
        Self {
            property: declaration.property_css().to_string(),
            value: declaration.value().to_string(),
        }
    }

    fn new(property: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            property: property.into(),
            value: value.into(),
        }
    }
}

fn insert_emitted(
    out: &mut IndexMap<String, EmittedDeclaration>,
    property: impl Into<String>,
    value: impl Into<String>,
) {
    let property = property.into();
    out.insert(property.clone(), EmittedDeclaration::new(property, value));
}

fn compact_style_attr(declarations: &IndexMap<String, EmittedDeclaration>) -> String {
    compact_filtered_style_attr(declarations, |_| true)
}

fn compact_split_fill_path_style_attr(
    declarations: &IndexMap<String, EmittedDeclaration>,
) -> String {
    compact_filtered_style_attr(declarations, |property| {
        !matches!(
            property,
            "stroke"
                | "stroke-width"
                | "stroke-dasharray"
                | "stroke-linecap"
                | "stroke-linejoin"
                | "stroke-opacity"
        )
    })
}

fn compact_split_stroke_path_style_attr(
    declarations: &IndexMap<String, EmittedDeclaration>,
) -> String {
    compact_filtered_style_attr(declarations, |property| {
        !matches!(property, "fill" | "fill-opacity")
    })
}

fn compact_filtered_style_attr(
    declarations: &IndexMap<String, EmittedDeclaration>,
    include: impl Fn(&str) -> bool,
) -> String {
    declarations
        .values()
        .filter(|declaration| include(declaration.property.trim()))
        .map(|declaration| {
            format!(
                "{}:{} !important",
                declaration.property.trim(),
                declaration.value.trim()
            )
        })
        .collect::<Vec<_>>()
        .join(";")
}

fn div_style_prefix(declarations: &IndexMap<String, EmittedDeclaration>) -> String {
    declarations
        .values()
        .map(|declaration| {
            format!(
                "{}: {} !important; ",
                declaration.property.trim(),
                declaration.value.trim()
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::families::state::StateStyleClass;
    use serde_json::json;

    fn rect_node() -> StateDiagramRenderNode {
        StateDiagramRenderNode {
            id: "Ready".to_string(),
            label_style: String::new(),
            label: Some(json!("Ready")),
            description: None,
            dom_id: "state-Ready-0".to_string(),
            is_group: false,
            node_type: None,
            parent_id: None,
            css_classes: "first second statediagram-state".to_string(),
            css_compiled_styles: vec![
                "font-size:18px".to_string(),
                "fill:#111".to_string(),
                "font-size:20px".to_string(),
            ],
            css_styles: vec!["font-size:not-a-size".to_string(), "fill:#333".to_string()],
            dir: None,
            explicit_dir: None,
            padding: Some(8.0),
            padding_is_parser_default: false,
            rx: Some(10.0),
            ry: Some(10.0),
            shape: "rect".to_string(),
            deferred_pseudostate: None,
            position: None,
            color_index: None,
            wrapping_width: None,
            min_width: None,
        }
    }

    fn semantic_node(id: &str, shape: &str) -> StateDiagramRenderNode {
        let mut node = rect_node();
        node.id = id.to_string();
        node.dom_id = format!("state-{id}-0");
        node.label = Some(json!(id));
        node.shape = shape.to_string();
        node.css_classes.clear();
        node.css_compiled_styles.clear();
        node.css_styles.clear();
        node
    }

    #[test]
    fn plain_rect_style_cache_never_shares_with_a_typed_group() {
        let mut group = semantic_node("Group", "rect");
        group.node_type = Some("group".to_owned());
        let ordinary = semantic_node("Ordinary", "rect");
        let other = semantic_node("Other", "rect");
        for nodes in [
            vec![group.clone(), ordinary.clone(), other.clone()],
            vec![ordinary.clone(), group, other],
        ] {
            let mut model = StateDiagramRenderModel {
                nodes,
                ..Default::default()
            };
            model.style_classes.insert(
                "node".to_owned(),
                StateStyleClass {
                    id: "node".to_owned(),
                    styles: vec!["stroke-width:4px".to_owned()],
                    text_styles: Vec::new(),
                },
            );
            let plan = StateStylePlan::resolve_classic(&model, &json!({"look": "classic"}), true);
            let ordinary = plan.node("Ordinary").unwrap();
            let other = plan.node("Other").unwrap();
            let group = plan.node("Group").unwrap();
            assert_eq!(ordinary.stroke_width_override(), Some(4.0));
            assert_eq!(group.stroke_width_override(), None);
            assert!(std::ptr::eq(ordinary, other));
            assert!(!std::ptr::eq(ordinary, group));
        }
    }

    #[test]
    fn state_hidden_prefix_lookup_preserves_boundaries_and_scales_with_ids() {
        use merman_model::families::state::{StateNote, StateRecord};
        const COUNT: usize = 10_000;
        let mut model = StateDiagramRenderModel::default();
        let hidden = StateRecord {
            note: Some(StateNote {
                text: "hidden".into(),
                position: None,
            }),
            ..Default::default()
        };
        for index in 0..COUNT {
            let prefix = format!("state-{index}");
            model.states.insert(prefix.clone(), hidden.clone());
            let id = format!("{prefix}x----child");
            model.nodes.push(semantic_node(&id, "rect"));
            for suffix in ["visible", "latest"] {
                model.edges.push(StateDiagramRenderEdge {
                    id: format!("edge-{index}-{suffix}"),
                    start: id.clone(),
                    end: id.clone(),
                    ..Default::default()
                });
            }
            model.edges.push(StateDiagramRenderEdge {
                id: format!("{prefix}----edge"),
                start: id.clone(),
                end: id,
                ..Default::default()
            });
        }
        model.states.insert(String::new(), hidden);

        let plan = StateStylePlan::resolve_classic(&model, &json!({}), true);
        let svg_plan = plan.for_svg();
        let meter = OperationWorkMeter::new(Default::default());
        assert!(svg_plan.svg_visibility.get().is_none());
        let visibility = svg_plan
            .svg_visibility(&model.states, &model.edges, &meter)
            .unwrap();
        for (index, node) in model.nodes.iter().enumerate() {
            let prefix = format!("state-{index}");
            assert!(visibility.is_hidden(&prefix));
            assert!(visibility.is_hidden(&format!("{prefix}----child")));
            assert!(!visibility.is_hidden(&format!("{prefix}---child")));
            assert!(!visibility.is_hidden(&node.id));
            assert!(visibility.is_shadowed_self_loop_edge(&format!("edge-{index}-visible")));
            assert!(!visibility.is_shadowed_self_loop_edge(&format!("edge-{index}-latest")));
            assert!(!visibility.is_shadowed_self_loop_edge(&format!("{prefix}----edge")));
        }
        assert!(visibility.is_hidden(""));
        assert!(visibility.is_hidden("----child"));
        assert!(!visibility.is_hidden("---child"));

        assert!(plan.svg_visibility.get().is_none());
        let other_plan = plan.for_svg();
        let other = other_plan
            .svg_visibility(&HashMap::new(), &[], &meter)
            .unwrap();
        assert!(!other.is_hidden("state-0----child"));
        assert!(!other.is_shadowed_self_loop_edge("edge-0-visible"));
    }

    #[test]
    fn state_svg_visibility_observes_emit_cancellation_and_budget() {
        use merman_model::{OperationControl, families::state::StateNote};
        use merman_render_core::resources::{RenderResourcePolicy, ResourceLimitId};

        let mut model = StateDiagramRenderModel::default();
        model.states.insert(
            "prefix".repeat(1024),
            StateRecord {
                note: Some(StateNote {
                    text: "hidden".into(),
                    position: None,
                }),
                ..Default::default()
            },
        );
        let plan = StateStylePlan::resolve_classic(&model, &json!({}), true);
        let policy = RenderResourcePolicy::constrained();
        for checkpoints in [0, 6] {
            let control = OperationControl::new();
            control.cancel_after_checkpoints(checkpoints);
            let meter = OperationWorkMeter::new_with_control(policy, control);
            let svg_plan = plan.for_svg();
            assert!(svg_plan.svg_visibility.get().is_none());
            assert!(matches!(
                svg_plan.svg_visibility(&model.states, &model.edges, &meter),
                Err(OperationWorkError::Cancelled(error)) if error.phase == OperationPhase::Emit
            ));
        }
        let meter = OperationWorkMeter::new(
            policy
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 7)
                .unwrap(),
        );
        assert!(matches!(
            plan.for_svg()
                .svg_visibility(&model.states, &model.edges, &meter),
            Err(OperationWorkError::ResourceLimitExceeded(_))
        ));
        assert_eq!(meter.used(), 7);
    }

    #[test]
    fn source_typography_is_one_decision_for_measurement_and_svg_emission() {
        let mut model = StateDiagramRenderModel::default();
        model.style_classes.insert(
            "source-type".to_string(),
            StateStyleClass {
                id: "source-type".to_string(),
                styles: vec![
                    "font-family:\"Class Sans\", serif".to_string(),
                    "font-size:18px".to_string(),
                    "font-weight:bolder".to_string(),
                    "font-style:italic".to_string(),
                ],
                text_styles: Vec::new(),
            },
        );
        let mut class_only = semantic_node("ClassOnly", "rect");
        class_only.css_classes = "source-type".to_string();
        let mut overridden = semantic_node("Overridden", "rect");
        overridden.css_classes = "source-type".to_string();
        overridden.css_styles = vec![
            "font-size:21px".to_string(),
            "font-weight:lighter".to_string(),
        ];
        overridden.label_style =
            "font-family:\"Final Sans\", monospace;font-style:oblique".to_string();
        model.nodes.extend([class_only, overridden]);

        let plan = StateStylePlan::resolve_classic(&model, &json!({}), true);
        let class_only = plan.node("ClassOnly").expect("class-only node style");
        let class_request = class_only.resolved_label_typography().text_style();
        assert_eq!(
            class_request.font_family.as_deref(),
            Some("\"Class Sans\", serif")
        );
        assert_eq!(class_request.font_size, 18.0);
        assert_eq!(class_request.font_weight.as_deref(), Some("700"));
        assert_eq!(class_request.font_style.as_deref(), Some("italic"));
        assert!(
            class_only
                .label_style_attr()
                .contains("font-family:\"Class Sans\", serif !important")
        );
        assert!(
            class_only
                .label_style_attr()
                .contains("font-size:18px !important")
        );
        assert!(
            class_only
                .label_style_attr()
                .contains("font-weight:700 !important")
        );
        assert!(
            class_only
                .label_style_attr()
                .contains("font-style:italic !important")
        );

        let overridden = plan.node("Overridden").expect("overridden node style");
        let overridden_request = overridden.resolved_label_typography().text_style();
        assert_eq!(
            overridden_request.font_family.as_deref(),
            Some("\"Final Sans\", monospace")
        );
        assert_eq!(overridden_request.font_size, 21.0);
        assert_eq!(overridden_request.font_weight.as_deref(), Some("100"));
        assert_eq!(overridden_request.font_style.as_deref(), Some("oblique"));
        assert!(
            overridden
                .label_style_attr()
                .contains("font-family:\"Final Sans\", monospace !important")
        );
        assert!(
            overridden
                .label_style_attr()
                .contains("font-size:21px !important")
        );
        assert!(
            overridden
                .label_style_attr()
                .contains("font-weight:100 !important")
        );
        assert!(
            overridden
                .label_style_attr()
                .contains("font-style:oblique !important")
        );
    }

    #[test]
    fn group_titles_keep_class_typography_when_inline_styles_change_leaf_labels() {
        let mut model = StateDiagramRenderModel::default();
        model.style_classes.insert(
            "title".to_string(),
            StateStyleClass {
                id: "title".to_string(),
                styles: vec!["font-size:18px".to_string()],
                text_styles: vec!["font-family:\"Class Sans\", serif".to_string()],
            },
        );
        for (id, shape, is_group) in [
            ("Composite", "roundedWithTitle", true),
            ("CompositeLeaf", "roundedWithTitle", false),
            ("NoteGroup", "noteGroup", true),
            ("Leaf", "rect", false),
        ] {
            let mut node = semantic_node(id, shape);
            node.is_group = is_group;
            node.css_classes = "title".to_string();
            node.css_styles = vec!["font-size:32px".to_string()];
            node.label_style = "font-family:\"Inline Sans\", monospace".to_string();
            model.nodes.push(node);
        }

        let plan = StateStylePlan::resolve_classic(&model, &json!({}), true);
        for id in ["Composite", "CompositeLeaf"] {
            let node = plan.node(id).expect("composite style");
            assert_eq!(
                node.resolved_label_typography().text_style().font_size,
                18.0
            );
            assert!(
                node.label_style_attr()
                    .contains("font-size:18px !important")
            );
            assert!(
                node.label_style_attr()
                    .contains("font-family:\"Class Sans\", serif !important")
            );
        }
        for id in ["Composite", "NoteGroup"] {
            let typography = plan
                .node(id)
                .expect("group style")
                .resolved_cluster_label_typography()
                .text_style();
            assert_eq!(typography.font_size, 18.0);
            assert_eq!(
                typography.font_family.as_deref(),
                Some("\"Class Sans\", serif")
            );
        }
        for id in ["NoteGroup", "Leaf"] {
            let typography = plan
                .node(id)
                .expect("node style")
                .resolved_label_typography()
                .text_style();
            assert_eq!(typography.font_size, 32.0);
            assert_eq!(
                typography.font_family.as_deref(),
                Some("\"Inline Sans\", monospace")
            );
        }
    }

    #[test]
    fn source_font_stack_rejects_unquoted_css_wide_keywords_in_any_position() {
        assert!(merman_render_core::text::parse_css_font_stack("Excalifont, inherit").is_none());
        assert!(merman_render_core::text::parse_css_font_stack("initial, Excalifont").is_none());
        assert!(merman_render_core::text::parse_css_font_stack("Family unset, serif").is_none());

        let quoted = merman_render_core::text::parse_css_font_stack("\"inherit\", Excalifont")
            .expect("quoted CSS-wide text remains a valid family name");
        assert_eq!(quoted.as_css(), "\"inherit\", \"Excalifont\"");
    }

    #[test]
    fn hand_drawn_source_paints_reach_only_the_upstream_shape_surfaces() {
        let source_styles = vec![
            "fill:#111827".to_string(),
            "stroke:#2563eb".to_string(),
            "stroke-width:6px".to_string(),
        ];
        let mut model = StateDiagramRenderModel::default();
        model.style_classes.insert(
            "source-paint".to_string(),
            StateStyleClass {
                id: "source-paint".to_string(),
                styles: source_styles,
                text_styles: Vec::new(),
            },
        );

        for (id, shape) in [
            ("Ordinary", "rect"),
            ("Note", "note"),
            ("Choice", "choice"),
            ("Fork", "fork"),
            ("Join", "join"),
            ("End", "stateEnd"),
            ("Start", "stateStart"),
        ] {
            let mut node = semantic_node(id, shape);
            node.css_classes = "source-paint".to_string();
            model.nodes.push(node);
        }
        for (id, shape) in [("Composite", "roundedWithTitle"), ("Divider", "divider")] {
            let mut node = semantic_node(id, shape);
            node.is_group = true;
            node.node_type = Some("group".to_string());
            node.css_classes = "source-paint".to_string();
            model.nodes.push(node);
        }

        let plan = StateStylePlan::resolve_classic(&model, &json!({ "look": "handDrawn" }), true);

        for id in ["Ordinary", "Choice", "End"] {
            let node = plan.node(id).unwrap_or_else(|| panic!("prepared {id}"));
            assert_eq!(node.fill_override(), Some("#111827"), "{id}");
            assert_eq!(node.stroke_override(), Some("#2563eb"), "{id}");
            assert_eq!(node.stroke_width_override(), Some(6.0), "{id}");
        }
        let end = plan.node("End").expect("prepared End");
        assert!(
            end.special_state_inner_fill_path_style_attr()
                .contains("fill:#111827 !important")
        );
        assert!(
            end.special_state_inner_stroke_path_style_attr()
                .contains("stroke:#2563eb !important")
        );

        for id in ["Note", "Fork", "Join"] {
            let node = plan.node(id).unwrap_or_else(|| panic!("prepared {id}"));
            assert_eq!(node.fill_override(), None, "{id}");
            assert_eq!(node.stroke_override(), None, "{id}");
            assert_eq!(node.stroke_width_override(), Some(6.0), "{id}");
        }

        for id in ["Start", "Composite", "Divider"] {
            let node = plan.node(id).unwrap_or_else(|| panic!("prepared {id}"));
            assert_eq!(node.fill_override(), None, "{id}");
            assert_eq!(node.stroke_override(), None, "{id}");
            assert_eq!(node.stroke_width_override(), None, "{id}");
        }
    }
}
