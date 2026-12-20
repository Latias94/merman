//! Operation-local Flowchart edge source-style plan.

use super::compiled::admitted_flowchart_source_stroke_width;
use super::{
    FlowchartTextStyleResolution,
    compiled::{
        FlowchartCompiledStyles, FlowchartEdgeSourceStyleBytes, FlowchartPreparedClassStyles,
        flowchart_compile_prepared_styles,
    },
    first_label_rect_style,
};
#[cfg(feature = "layout-grid")]
use crate::class_style::FlowchartPreparedClassShell;
#[cfg(any(feature = "canonical-edge-paint", test))]
use crate::markers::FlowchartPointMarkerWidth;
use crate::{
    class_style::FlowchartClassDefinitions, projection::FlowchartEdgeKey,
    source_style::FlowchartSourceFacetStatus, stylesheet::flowchart_classdef_cssom_string,
    theme::FlowchartCompatibilityBinding,
};
use indexmap::IndexMap;
use merman_model::families::flowchart::{
    render_graph::RenderEdge as FlowEdge, render_graph::RenderGraph as FlowchartModel,
};
#[cfg(feature = "layout-shoal-flat")]
use merman_render_core::layout_work::OperationLayoutWorkControl;
use merman_render_core::{Error, Result, config, mermaid_style, resources, text};
use rustc_hash::FxHashMap;
#[cfg(feature = "layout-grid")]
use std::borrow::Cow;
use std::cell::OnceCell;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlowchartEdgeAnimationResolution {
    generated_class: Option<&'static str>,
    active: bool,
}

impl FlowchartEdgeAnimationResolution {
    fn resolve(edge: &FlowEdge, styles: &FlowchartCompiledStyles) -> Self {
        // Mermaid 11.16.1 `edges.js` derives a fast class from `animate` and then lets the
        // explicit `animation` speed replace it. In particular, `animate: false, animation: fast`
        // is animated. Source declarations are resolved separately because their inline CSS can
        // replace the computed animation name after the generated class is attached.
        let explicit_animation = edge
            .animation
            .as_deref()
            .map(str::trim)
            .filter(|animation| !animation.is_empty());
        let generated_class = match explicit_animation {
            Some(animation) if animation.eq_ignore_ascii_case("slow") => {
                Some("edge-animation-slow")
            }
            Some(_) => Some("edge-animation-fast"),
            None if edge.animate == Some(true) => Some("edge-animation-fast"),
            None => None,
        };
        Self {
            active: styles
                .edge_animation_active()
                .unwrap_or(edge.animate == Some(true) || explicit_animation.is_some()),
            generated_class,
        }
    }

    pub const fn class(self) -> Option<&'static str> {
        self.generated_class
    }

    pub const fn is_active(self) -> bool {
        self.active
    }
}

#[derive(Debug)]
struct PreparedEdgeLabelTypography {
    base: text::TextStyle,
    style: text::TextStyle,
    _reservation: Option<resources::PreparedTextRetainedReservation>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EdgeLabelTypographyPurpose {
    Ordinary,
    LabelRect,
}

#[cfg(feature = "layout-grid")]
fn grid_label_cascade(parent: &text::TextStyle) -> mermaid_style::TextStyleCascade<'_> {
    // Mermaid renders into an HTML document. `rem` uses its initial root font size even when
    // the diagram's SVG root has an authored font size.
    const DOCUMENT_ROOT_FONT_SIZE_PX: f64 = 16.0;
    mermaid_style::TextStyleCascade::new(
        parent,
        mermaid_style::CssFontSizeContext::new(parent.font_size, DOCUMENT_ROOT_FONT_SIZE_PX),
    )
}

#[cfg(feature = "layout-grid")]
fn grid_label_inline_style<'a>(
    cascade: mermaid_style::TextStyleCascade<'a>,
    inline: Option<&FlowchartCompiledStyles>,
) -> FlowchartTextStyleResolution<'a> {
    match inline {
        Some(inline) => inline.resolve_edge_label_text_style(cascade),
        None => FlowchartTextStyleResolution {
            style: cascade.finish(),
            terminal_foreground: None,
            html_geometry: Default::default(),
        },
    }
}

#[cfg(feature = "layout-grid")]
fn grid_html_label_style<'a>(
    base: &'a text::TextStyle,
    inline: Option<&FlowchartCompiledStyles>,
    nodes: Option<&FlowchartPreparedClassShell>,
) -> FlowchartTextStyleResolution<'a> {
    // `.nodes > *` matches the outer label group. The inner `.label`, XHTML div and XHTML
    // span each receive the helper's inline declaration. `.nodes span` competes at the span.
    let mut outer = grid_label_cascade(base);
    if let Some(nodes) = nodes {
        nodes.observe_grid_html_label_fonts(&mut outer);
    }
    let outer = outer.finish();
    let mut group = grid_label_cascade(&outer);
    if outer.font_family != base.font_family
        && let Some(family) = &base.font_family
    {
        // Flow's default `.label` rule supplies the diagram font family at the inner group.
        group.observe("font-family", family, false);
    }
    if let Some(inline) = inline {
        inline.observe_label_fonts(&mut group);
    }
    let group = group.finish();
    let mut div = grid_label_cascade(&group);
    if let Some(inline) = inline {
        inline.observe_label_fonts(&mut div);
    }
    let div = div.finish();
    let mut span = grid_label_cascade(&div);
    if let Some(nodes) = nodes {
        nodes.observe_grid_html_label_fonts(&mut span);
    }
    let resolved = grid_label_inline_style(span, inline);
    FlowchartTextStyleResolution {
        style: Cow::Owned(resolved.style.into_owned()),
        terminal_foreground: resolved.terminal_foreground,
        html_geometry: resolved.html_geometry,
    }
}

impl PreparedEdgeLabelTypography {
    fn matches_base(&self, base: &text::TextStyle) -> bool {
        self.base.font_family == base.font_family
            && self.base.font_size.to_bits() == base.font_size.to_bits()
            && self.base.font_weight == base.font_weight
            && self.base.font_style == base.font_style
    }

    fn new(
        base: &text::TextStyle,
        style: text::TextStyle,
        work: Option<&Arc<resources::OperationWorkMeter>>,
    ) -> Result<Self> {
        let mut retained = std::mem::size_of::<Self>();
        for typography in [base, &style] {
            for value in [
                &typography.font_family,
                &typography.font_weight,
                &typography.font_style,
            ] {
                retained = retained.saturating_add(value.as_ref().map_or(0, String::len));
            }
        }
        let reservation = work
            .map(|work| work.reserve_prepared_text_retained_bytes(retained))
            .transpose()?;
        Ok(Self {
            base: base.clone(),
            style,
            _reservation: reservation,
        })
    }
}

#[derive(Debug)]
struct FlowchartEdgeStyleArtifact {
    emission: FlowchartCompiledStyles,
    projected_source_style_bytes: FlowchartEdgeSourceStyleBytes,
    source_stroke_width_status: FlowchartSourceFacetStatus,
    source_stroke_width_value: Option<f32>,
}

#[derive(Debug, Clone, Copy)]
struct FlowchartEdgePathSourceFacets {
    stroke_width: FlowchartSourceFacetStatus,
    stroke_width_value: Option<f32>,
}

impl Default for FlowchartEdgePathSourceFacets {
    fn default() -> Self {
        Self {
            stroke_width: FlowchartSourceFacetStatus::Absent,
            stroke_width_value: None,
        }
    }
}

#[derive(Debug)]
struct FlowchartStructuralEdgePathStyle {
    class: &'static str,
    facets: FlowchartEdgePathSourceFacets,
}

impl FlowchartStructuralEdgePathStyle {
    fn prepare(
        class_defs: &FlowchartClassDefinitions<'_>,
        work: &resources::OperationWorkMeter,
    ) -> Result<Vec<Self>> {
        let mut definitions = ["root", "nodes", "edgePaths", "edges"]
            .into_iter()
            .filter_map(|class| {
                class_defs
                    .source()
                    .get_index_of(class)
                    .map(|index| (index, class))
            })
            .collect::<Vec<_>>();
        definitions.sort_unstable_by_key(|(index, _)| *index);
        let mut styles = Vec::with_capacity(definitions.len());
        for (_, class) in definitions {
            let shape = {
                let Some(styles) = class_defs
                    .prepare_shell_cssom(class, |units| work.charge(units).map_err(Into::into))?
                else {
                    continue;
                };
                // Invalid and resource-bearing declarations are absent from the emitted CSSOM.
                flowchart_classdef_cssom_string(&styles.shape)
            };
            if shape.is_empty() {
                continue;
            }
            // The CSSOM projection is a semicolon-delimited CSS declaration list, whereas the
            // compatibility compiler accepts individual declarations or Mermaid comma groups.
            let mut emitted_declarations = Vec::new();
            mermaid_style::visit_style_declaration_boundaries_with_checkpoints(
                &shape,
                &mut || work.charge(1),
                |boundary| {
                    emitted_declarations.push(boundary.raw().to_owned());
                    Ok(true)
                },
            )?;
            let compiled = flowchart_compile_prepared_styles(
                &FlowchartPreparedClassStyles::default(),
                &[],
                &emitted_declarations,
                &[],
                Some(work),
            )?;
            styles.push(Self {
                class,
                facets: FlowchartEdgePathSourceFacets {
                    stroke_width: compiled.source_stroke_width_status(),
                    stroke_width_value: compiled.admitted_stroke_width_value(),
                },
            });
        }
        Ok(styles)
    }

    fn matches_path(&self, html_labels: bool, edges_group: bool, nested_root: bool) -> bool {
        // Native `.CLASS path` reaches descendants; HTML `.CLASS > *` reaches only the edge
        // group's direct path children. Recursive Dagre roots are nested beneath `.nodes`.
        match self.class {
            "edgePaths" => true,
            "edges" => edges_group,
            "root" => !html_labels,
            "nodes" => !html_labels && nested_root,
            _ => unreachable!("only fixed edge ancestor classes are prepared"),
        }
    }
}

#[derive(Debug, Clone)]
struct PreparedEdgeStyles {
    has_label: bool,
    typography_purpose: EdgeLabelTypographyPurpose,
    layout_typography: OnceCell<Arc<PreparedEdgeLabelTypography>>,
    terminal_typography: OnceCell<Arc<PreparedEdgeLabelTypography>>,
    artifact: Arc<FlowchartEdgeStyleArtifact>,
    path_sources: OnceCell<FlowchartEdgePathSourceFacets>,
    animation: FlowchartEdgeAnimationResolution,
    label_rect: Option<Arc<FlowchartCompiledStyles>>,
    // The outer option records preparation. The inner option holds the numeric CSS width.
    stroke_width: Option<Option<f32>>,
}

#[derive(Debug)]
pub struct FlowchartEdgeStylePlan {
    #[cfg(any(feature = "canonical-edge-paint", test))]
    pub(crate) recent_point_metrics: std::cell::Cell<Option<super::super::svg::PointMetrics>>,
    typography_work: Option<Arc<resources::OperationWorkMeter>>,
    #[cfg(test)]
    edges: FxHashMap<String, PreparedEdgeStyles>,
    edge_occurrences: Vec<PreparedEdgeStyles>,
    structural_path_styles: Vec<FlowchartStructuralEdgePathStyle>,
    #[cfg(feature = "layout-shoal-flat")]
    shoal_path_sources: OnceCell<FlowchartEdgePathSourceFacets>,
    #[cfg(test)]
    parsed_class_declaration_count: usize,
}

impl FlowchartEdgeStylePlan {
    pub fn prepare_with_class_definitions(
        model: &FlowchartModel,
        effective_config: &merman_model::presentation::PresentationConfig,
        label_rect: bool,
        class_defs: &FlowchartClassDefinitions<'_>,
        work_meter: &resources::OperationWorkMeter,
    ) -> Result<Self> {
        let default_edge_style = model
            .edge_defaults
            .as_ref()
            .map_or(&[][..], |defaults| defaults.style.as_slice());
        let mut plan = Self::prepare(
            &model.class_defs,
            &model.edges,
            default_edge_style,
            config::mermaid_config_diagram_look(effective_config).is_hand_drawn(),
            label_rect,
            work_meter,
        )?;
        if !model.edges.is_empty() {
            plan.structural_path_styles =
                FlowchartStructuralEdgePathStyle::prepare(class_defs, work_meter)?;
        }
        Ok(plan)
    }

    fn prepare(
        class_defs: &IndexMap<String, Vec<String>>,
        edges: &[FlowEdge],
        default_edge_style: &[String],
        hand_drawn: bool,
        label_rect: bool,
        work_meter: &resources::OperationWorkMeter,
    ) -> Result<Self> {
        let class_styles = FlowchartPreparedClassStyles::prepare(
            class_defs,
            edges
                .iter()
                .flat_map(|edge| edge.classes.iter().map(String::as_str)),
            Some(work_meter),
        )?;
        #[cfg(test)]
        let parsed_class_declaration_count = class_styles.parsed_declaration_count();
        #[cfg(test)]
        let mut prepared_edges =
            FxHashMap::with_capacity_and_hasher(edges.len(), Default::default());
        let mut prepared_edge_occurrences = Vec::with_capacity(edges.len());
        let mut shared_edge_artifacts: FxHashMap<
            (&[String], &[String]),
            Arc<FlowchartEdgeStyleArtifact>,
        > = FxHashMap::default();

        let empty_class_styles = FlowchartPreparedClassStyles::default();
        let default_label_rect = label_rect
            .then(|| default_edge_style.first())
            .flatten()
            .map(|style| {
                flowchart_compile_prepared_styles(
                    &empty_class_styles,
                    &[],
                    std::slice::from_ref(style),
                    &[],
                    Some(work_meter),
                )
            })
            .transpose()?
            .map(FlowchartCompiledStyles::into_label_rect_artifact)
            .map(Arc::new);
        let mut shared_label_rects: FxHashMap<&str, Arc<FlowchartCompiledStyles>> =
            FxHashMap::default();

        for edge in edges {
            let cache_key = (edge.classes.as_slice(), edge.style.as_slice());
            let artifact = if let Some(artifact) = shared_edge_artifacts.get(&cache_key) {
                Arc::clone(artifact)
            } else {
                let emission = flowchart_compile_prepared_styles(
                    &class_styles,
                    &edge.classes,
                    default_edge_style,
                    &edge.style,
                    Some(work_meter),
                )?;
                let Some(projected_source_style_bytes) = emission
                    .projected_edge_source_style_bytes(default_edge_style, &edge.style, hand_drawn)
                else {
                    work_meter.check_svg_append(usize::MAX, 1)?;
                    unreachable!("overflowing edge source-style projection must be rejected")
                };
                let (source_stroke_width_status, source_stroke_width_value) = if hand_drawn {
                    let declared = emission.inline_stroke_width();
                    let width = declared.flatten();
                    (
                        FlowchartSourceFacetStatus::from_parts(declared.is_some(), width.is_some()),
                        width,
                    )
                } else {
                    (
                        emission.source_stroke_width_status(),
                        emission.admitted_stroke_width_value(),
                    )
                };
                let artifact = Arc::new(FlowchartEdgeStyleArtifact {
                    source_stroke_width_status,
                    source_stroke_width_value,
                    emission: emission.into_edge_artifact(hand_drawn),
                    projected_source_style_bytes,
                });
                shared_edge_artifacts.insert(cache_key, Arc::clone(&artifact));
                artifact
            };
            let prepared_label_rect = if !label_rect {
                None
            } else if let Some(shared) = &default_label_rect {
                Some(Arc::clone(shared))
            } else if let Some(style) = first_label_rect_style(default_edge_style, &edge.style) {
                if let Some(shared) = shared_label_rects.get(style.as_str()) {
                    Some(Arc::clone(shared))
                } else {
                    let compiled = flowchart_compile_prepared_styles(
                        &empty_class_styles,
                        &[],
                        std::slice::from_ref(style),
                        &[],
                        Some(work_meter),
                    )?
                    .into_label_rect_artifact();
                    let compiled = Arc::new(compiled);
                    shared_label_rects.insert(style.as_str(), Arc::clone(&compiled));
                    Some(compiled)
                }
            } else {
                None
            };
            let prepared = PreparedEdgeStyles {
                has_label: edge.label.as_deref().is_some_and(|label| !label.is_empty()),
                typography_purpose: if label_rect {
                    EdgeLabelTypographyPurpose::LabelRect
                } else {
                    EdgeLabelTypographyPurpose::Ordinary
                },
                layout_typography: OnceCell::new(),
                terminal_typography: OnceCell::new(),
                stroke_width: None,
                animation: FlowchartEdgeAnimationResolution::resolve(edge, &artifact.emission),
                artifact,
                path_sources: OnceCell::new(),
                label_rect: prepared_label_rect,
            };
            #[cfg(test)]
            prepared_edges.insert(edge.id.to_string(), prepared.clone());
            prepared_edge_occurrences.push(prepared);
        }

        Ok(Self {
            #[cfg(any(feature = "canonical-edge-paint", test))]
            recent_point_metrics: Default::default(),
            typography_work: None,
            #[cfg(test)]
            edges: prepared_edges,
            edge_occurrences: prepared_edge_occurrences,
            structural_path_styles: Vec::new(),
            #[cfg(feature = "layout-shoal-flat")]
            shoal_path_sources: OnceCell::new(),
            #[cfg(test)]
            parsed_class_declaration_count,
        })
    }

    #[cfg(test)]
    fn edge(&self, edge_id: &str) -> Result<&FlowchartCompiledStyles> {
        self.edges
            .get(edge_id)
            .map(|styles| &styles.artifact.emission)
            .ok_or_else(|| Error::InvalidModel {
                message: format!("missing prepared Flowchart edge style for `{edge_id}`"),
            })
    }

    fn occurrence(&self, key: FlowchartEdgeKey) -> Result<&PreparedEdgeStyles> {
        self.edge_occurrences
            .get(key.semantic_index())
            .ok_or_else(|| Error::InvalidModel {
                message: format!(
                    "missing prepared Flowchart edge occurrence {}",
                    key.semantic_index()
                ),
            })
    }

    pub fn edge_for(&self, key: FlowchartEdgeKey) -> Result<&FlowchartCompiledStyles> {
        Ok(&self.occurrence(key)?.artifact.emission)
    }

    pub fn bind_path_sources_for(
        &self,
        key: FlowchartEdgeKey,
        html_labels: bool,
        edges_group: bool,
        nested_root: bool,
        work: &resources::OperationWorkMeter,
    ) -> Result<()> {
        let occurrence = self.occurrence(key)?;
        #[cfg(feature = "layout-shoal-flat")]
        if self.shoal_path_sources.get().is_some() {
            return Ok(());
        }
        if occurrence.path_sources.get().is_some() {
            return Ok(());
        }
        let sources = self.resolve_path_sources(html_labels, edges_group, nested_root, || {
            work.charge(1).map_err(Into::into)
        })?;
        let _ = occurrence.path_sources.set(sources);
        Ok(())
    }

    /// Bind native Shoal paths before layout so routing and paint share the same cascade.
    #[cfg(feature = "layout-shoal-flat")]
    #[doc(hidden)]
    pub fn bind_shoal_path_sources(
        &self,
        compatibility: &FlowchartCompatibilityBinding,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<()> {
        if self.structural_path_styles.is_empty() || self.shoal_path_sources.get().is_some() {
            return Ok(());
        }
        let html_labels = compatibility.html_labels;
        // Shoal Flowchart and Agentflow emit edges in the top-level `.edgePaths` group. In
        // SVG-label hand-drawn mode classDef shape selectors only target nodes and clusters.
        let sources = if !html_labels && compatibility.look.is_hand_drawn() {
            FlowchartEdgePathSourceFacets::default()
        } else {
            self.resolve_path_sources(html_labels, false, false, || work.charge_adapter(1))?
        };
        let _ = self.shoal_path_sources.set(sources);
        Ok(())
    }

    fn resolve_path_sources(
        &self,
        html_labels: bool,
        edges_group: bool,
        nested_root: bool,
        mut charge: impl FnMut() -> Result<()>,
    ) -> Result<FlowchartEdgePathSourceFacets> {
        let mut sources = FlowchartEdgePathSourceFacets::default();
        for style in &self.structural_path_styles {
            charge()?;
            if !style.matches_path(html_labels, edges_group, nested_root) {
                continue;
            }
            // Every generated class declaration is important and has the same specificity.
            // Catalog order therefore chooses each property independently.
            if !style.facets.stroke_width.is_absent() {
                sources.stroke_width = style.facets.stroke_width;
                sources.stroke_width_value = style.facets.stroke_width_value;
            }
        }
        Ok(sources)
    }

    #[cfg(test)]
    fn edge_source_stroke_width_status_for(
        &self,
        key: FlowchartEdgeKey,
    ) -> Result<FlowchartSourceFacetStatus> {
        Ok(self.occurrence(key)?.artifact.source_stroke_width_status)
    }

    pub fn with_resolved_stroke_widths(
        mut self,
        model: &FlowchartModel,
        compatibility: &FlowchartCompatibilityBinding,
        work: &resources::OperationWorkMeter,
    ) -> Result<Self> {
        let hand_drawn = compatibility.look.is_hand_drawn();
        for (index, edge) in model.edges.iter().enumerate() {
            work.checkpoint(merman_model::OperationPhase::Layout)?;
            let key = FlowchartEdgeKey::new(index);
            let width = self.resolve_edge_stroke_width(
                key,
                edge,
                compatibility
                    .connector_stroke_width
                    .unwrap_or(compatibility.node_stroke_width),
                hand_drawn,
            )?;
            self.edge_occurrences[index].stroke_width = Some(width);
        }
        Ok(self)
    }

    pub fn stroke_outset_for(&self, key: FlowchartEdgeKey) -> Result<Option<f64>> {
        let occurrence = self.occurrence(key)?;
        let mut resolved = occurrence.stroke_width.ok_or_else(|| Error::InvalidModel {
            message: format!(
                "missing prepared Flowchart stroke width for edge occurrence {}",
                key.semantic_index()
            ),
        })?;
        let path_sources = occurrence.path_sources.get();
        #[cfg(feature = "layout-shoal-flat")]
        let path_sources = self.shoal_path_sources.get().or(path_sources);
        if let Some(source) = path_sources.filter(|source| !source.stroke_width.is_absent()) {
            // Generated class rules are important, but important declarations emitted directly
            // on the path retain inline specificity. Unknown winners must stay unbounded.
            resolved = match occurrence.artifact.emission.edge_important_stroke_width() {
                Some(declaration) => admitted_flowchart_source_stroke_width(declaration.value()),
                None => source.stroke_width_value,
            };
        }
        Ok(resolved.map(|width| f64::from(width) / 2.0))
    }

    fn resolve_edge_stroke_width(
        &self,
        key: FlowchartEdgeKey,
        edge: &FlowEdge,
        mermaid_stroke_width: f32,
        hand_drawn: bool,
    ) -> Result<Option<f32>> {
        let artifact = &self.occurrence(key)?.artifact;
        let class_value = if hand_drawn {
            1.0
        } else {
            match edge.stroke.as_deref() {
                Some("thick") => 3.5,
                Some("invisible") => 0.0,
                _ => mermaid_stroke_width,
            }
        };
        Ok(match artifact.source_stroke_width_status {
            FlowchartSourceFacetStatus::Admitted => artifact.source_stroke_width_value,
            // Dynamic or invalid source CSS still owns precedence, but it has no numeric paint
            // extent that the headless viewport can safely claim.
            FlowchartSourceFacetStatus::Unverified => None,
            FlowchartSourceFacetStatus::Absent => Some(class_value),
        })
    }

    #[cfg(test)]
    fn animation(&self, edge_id: &str) -> Result<FlowchartEdgeAnimationResolution> {
        self.edges
            .get(edge_id)
            .map(|styles| styles.animation)
            .ok_or_else(|| Error::InvalidModel {
                message: format!("missing prepared Flowchart edge animation for `{edge_id}`"),
            })
    }

    pub fn animation_for(&self, key: FlowchartEdgeKey) -> Result<FlowchartEdgeAnimationResolution> {
        Ok(self.occurrence(key)?.animation)
    }

    pub(crate) fn marker_uses_margin_for(&self, key: FlowchartEdgeKey, neo: bool) -> Result<bool> {
        Ok(neo && !self.animation_for(key)?.is_active())
    }

    #[cfg(any(feature = "canonical-edge-paint", test))]
    pub(crate) fn point_marker_width_for(
        &self,
        key: FlowchartEdgeKey,
        edge: &FlowEdge,
        style: merman_theme_contract::v2::MarkerStyle,
    ) -> Result<FlowchartPointMarkerWidth> {
        let occurrence = self.occurrence(key)?;
        if style != merman_theme_contract::v2::MarkerStyle::Classic {
            let width = if occurrence.stroke_width.is_some() {
                self.stroke_outset_for(key)?
                    .map(|outset| (2.0 * outset) as f32)
            } else {
                occurrence.artifact.source_stroke_width_value
            };
            return Ok(width
                .map(FlowchartPointMarkerWidth::themed)
                .unwrap_or_default());
        }
        let _ = edge;
        let width = if occurrence.stroke_width.is_some() {
            self.stroke_outset_for(key)?
                .map(|outset| (2.0 * outset) as f32)
        } else {
            occurrence.artifact.source_stroke_width_value
        };
        Ok(width
            .map(FlowchartPointMarkerWidth::new)
            .unwrap_or_default())
    }

    pub fn edge_label_text_style_for<'a>(
        &'a self,
        key: FlowchartEdgeKey,
        base: &'a text::TextStyle,
    ) -> Result<FlowchartTextStyleResolution<'a>> {
        let mut resolved = self
            .edge_for(key)?
            .effective_edge_label_text_style_with_provenance(base);
        self.record_layout_typography(
            key,
            base,
            resolved.as_ref(),
            EdgeLabelTypographyPurpose::Ordinary,
        )?;
        let prepared = self
            .occurrence(key)?
            .layout_typography
            .get()
            .expect("recorded layout typography");
        if prepared.matches_base(base) {
            resolved.style = std::borrow::Cow::Borrowed(&prepared.style);
        }
        Ok(resolved)
    }

    #[cfg(any(
        test,
        all(
            feature = "layout-swimlane",
            any(feature = "diagram-flowchart", feature = "diagram-swimlane")
        )
    ))]
    pub(crate) fn label_rect_text_style_for<'a>(
        &'a self,
        key: FlowchartEdgeKey,
        base: &'a text::TextStyle,
    ) -> Result<FlowchartTextStyleResolution<'a>> {
        let mut resolved = match self.label_rect_for(key)? {
            Some(styles) => styles.effective_edge_label_text_style_with_provenance(base),
            None => FlowchartTextStyleResolution::borrowed(base),
        };
        self.record_layout_typography(
            key,
            base,
            resolved.as_ref(),
            EdgeLabelTypographyPurpose::LabelRect,
        )?;
        let prepared = self
            .occurrence(key)?
            .layout_typography
            .get()
            .expect("recorded layout typography");
        if prepared.matches_base(base) {
            resolved.style = std::borrow::Cow::Borrowed(&prepared.style);
        }
        Ok(resolved)
    }

    #[cfg(feature = "layout-grid")]
    pub(crate) fn grid_label_rect_text_style_for<'a>(
        &self,
        key: FlowchartEdgeKey,
        base: &'a text::TextStyle,
        mode: text::WrapMode,
        html_class_defs: Option<&FlowchartClassDefinitions<'_>>,
    ) -> Result<FlowchartTextStyleResolution<'a>> {
        let inline = self.label_rect_for(key)?;
        let nodes = html_class_defs
            .map(|classes| {
                classes.prepare_shell("nodes", |units| {
                    if let Some(work) = &self.typography_work {
                        work.charge(units)?;
                    }
                    Ok(())
                })
            })
            .transpose()?
            .flatten();
        let resolved = if mode == text::WrapMode::HtmlLike && (inline.is_some() || nodes.is_some())
        {
            grid_html_label_style(base, inline, nodes.as_deref())
        } else {
            grid_label_inline_style(grid_label_cascade(base), inline)
        };
        self.record_layout_typography(
            key,
            base,
            resolved.as_ref(),
            EdgeLabelTypographyPurpose::LabelRect,
        )?;
        Ok(resolved)
    }

    #[cfg(feature = "layout-grid")]
    pub(crate) fn grid_label_rect_svg_wrap_style<'a>(
        &'a self,
        key: FlowchartEdgeKey,
        base: &'a text::TextStyle,
    ) -> Result<Cow<'a, text::TextStyle>> {
        let occurrence = self.occurrence(key)?;
        if let Some(layout) = occurrence
            .layout_typography
            .get()
            .filter(|layout| layout.matches_base(base))
        {
            return Ok(Cow::Borrowed(&layout.style));
        }
        Ok(
            grid_label_inline_style(grid_label_cascade(base), occurrence.label_rect.as_deref())
                .style,
        )
    }

    #[cfg(feature = "layout-grid")]
    pub(crate) fn grid_label_rect_svg_bbox_style<'a>(
        &self,
        key: FlowchartEdgeKey,
        wrap_style: &'a text::TextStyle,
    ) -> Result<Cow<'a, text::TextStyle>> {
        // createFormattedText wraps inside the styled group before applying the same style
        // to the final `<text>`. Relative sizes resolve against the group on that second pass.
        let mut cascade = grid_label_cascade(wrap_style);
        if let Some(size) = self
            .label_rect_for(key)?
            .and_then(FlowchartCompiledStyles::label_font_size)
        {
            cascade.observe("font-size", size.value(), size.important());
        }
        Ok(cascade.finish())
    }

    pub fn with_typography_work_meter(mut self, work: Arc<resources::OperationWorkMeter>) -> Self {
        self.typography_work = Some(work);
        self
    }

    fn record_layout_typography(
        &self,
        key: FlowchartEdgeKey,
        base: &text::TextStyle,
        style: &text::TextStyle,
        purpose: EdgeLabelTypographyPurpose,
    ) -> Result<()> {
        let occurrence = self.occurrence(key)?;
        debug_assert_eq!(occurrence.typography_purpose, purpose);
        let slot = &occurrence.layout_typography;
        if slot.get().is_some() {
            return Ok(());
        }
        let prepared =
            PreparedEdgeLabelTypography::new(base, style.clone(), self.typography_work.as_ref())?;
        let _ = slot.set(Arc::new(prepared));
        Ok(())
    }

    pub fn bind_terminal_typography(&self, base: &text::TextStyle, label_rect: bool) -> Result<()> {
        for occurrence in &self.edge_occurrences {
            if !occurrence.has_label && occurrence.layout_typography.get().is_none() {
                continue;
            }
            debug_assert_eq!(
                occurrence.typography_purpose == EdgeLabelTypographyPurpose::LabelRect,
                label_rect
            );
            if let Some(terminal) = occurrence.terminal_typography.get() {
                debug_assert!(terminal.matches_base(base));
                continue;
            }
            let terminal = if let Some(layout) = occurrence
                .layout_typography
                .get()
                .filter(|layout| layout.matches_base(base))
            {
                Arc::clone(layout)
            } else {
                let style = if label_rect {
                    occurrence.label_rect.as_deref().map_or_else(
                        || base.clone(),
                        |source| source.effective_edge_label_text_style(base).into_owned(),
                    )
                } else {
                    occurrence
                        .artifact
                        .emission
                        .effective_edge_label_text_style(base)
                        .into_owned()
                };
                Arc::new(PreparedEdgeLabelTypography::new(
                    base,
                    style,
                    self.typography_work.as_ref(),
                )?)
            };
            let _ = occurrence.terminal_typography.set(terminal);
        }
        Ok(())
    }

    pub fn terminal_label_text_style(&self, key: FlowchartEdgeKey) -> Result<&text::TextStyle> {
        self.occurrence(key)?
            .terminal_typography
            .get()
            .map(|prepared| &prepared.style)
            .ok_or_else(|| Error::InvalidModel {
                message: format!(
                    "missing prepared Flowchart edge typography for {}",
                    key.semantic_index()
                ),
            })
    }

    #[cfg(test)]
    fn edge_source_style_svg_bytes(&self, edge_id: &str) -> Result<usize> {
        self.edges
            .get(edge_id)
            .map(|styles| styles.artifact.projected_source_style_bytes.parity)
            .ok_or_else(|| Error::InvalidModel {
                message: format!("missing prepared Flowchart edge style for `{edge_id}`"),
            })
    }

    /// Project the same source declarations as the selected edge writer.
    pub fn edge_source_style_svg_bytes_for(
        &self,
        key: FlowchartEdgeKey,
        repeat_inline: bool,
    ) -> Result<usize> {
        let projected = &self.occurrence(key)?.artifact.projected_source_style_bytes;
        Ok(if repeat_inline {
            projected.parity
        } else {
            projected.native
        })
    }

    pub(crate) fn label_rect_for(
        &self,
        key: FlowchartEdgeKey,
    ) -> Result<Option<&FlowchartCompiledStyles>> {
        Ok(self.occurrence(key)?.label_rect.as_deref())
    }

    #[cfg(test)]
    const fn parsed_class_declaration_count(&self) -> usize {
        self.parsed_class_declaration_count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn edge(id: &str, classes: &[&str], style: &[&str]) -> FlowEdge {
        FlowEdge {
            id: id.into(),
            from: "A".into(),
            to: "B".into(),
            label: Some("label".into()),
            label_type: None,
            edge_type: Some("arrow_point".into()),
            arrow: "normal".into(),
            start_marker: Default::default(),
            end_marker: Default::default(),
            is_user_defined_id: true,
            stroke: None,
            stroke_kind: Default::default(),
            visibility: Default::default(),
            interpolate: None,
            classes: classes.iter().map(|value| (*value).to_string()).collect(),
            style: style.iter().map(|value| (*value).to_string()).collect(),
            animate: None,
            animation: None,
            step: None,
            length: 1,
        }
    }

    #[test]
    fn shared_class_declarations_are_parsed_once_for_all_edges() {
        let class_defs = IndexMap::from([(
            "shared".to_string(),
            vec!["stroke:#ef4444,stroke-width:3px,color:#fff".to_string()],
        )]);
        let edges = vec![edge("e1", &["shared"], &[]), edge("e2", &["shared"], &[])];
        let meter = resources::OperationWorkMeter::new(
            resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        );

        let plan = FlowchartEdgeStylePlan::prepare(&class_defs, &edges, &[], false, false, &meter)
            .expect("prepare edge styles");

        assert_eq!(plan.parsed_class_declaration_count(), 3);
        assert_eq!(
            plan.edge("e1")
                .expect("prepared edge")
                .edge_marker_color(false),
            Some("#ef4444")
        );
        assert_eq!(
            plan.edge("e2")
                .expect("prepared edge")
                .edge_marker_color(false),
            Some("#ef4444")
        );
        assert!(std::sync::Arc::ptr_eq(
            &plan.edges.get("e1").expect("first edge").artifact,
            &plan.edges.get("e2").expect("second edge").artifact,
        ));
        let base = text::TextStyle::default();
        let resolution = plan
            .edge_label_text_style_for(FlowchartEdgeKey::new(0), &base)
            .expect("compiled edge label style");
        let foreground = resolution
            .terminal_foreground()
            .expect("compiled class color winner");
        assert_eq!(foreground.value(), "#fff");
        assert_eq!(
            foreground.provenance(),
            crate::style::FlowchartTerminalForegroundProvenance::AssignedClass
        );
    }

    #[test]
    fn duplicate_raw_edge_ids_keep_occurrence_scoped_styles() {
        let edges = vec![
            edge("duplicate", &[], &["stroke:#ef4444"]),
            edge("duplicate", &[], &["stroke:#2563eb"]),
        ];
        let meter = resources::OperationWorkMeter::new(
            resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        );
        let plan =
            FlowchartEdgeStylePlan::prepare(&IndexMap::new(), &edges, &[], false, false, &meter)
                .expect("prepare duplicate-id edge styles");

        assert_eq!(
            plan.edge_for(FlowchartEdgeKey::new(0))
                .expect("first occurrence")
                .edge_marker_color(false),
            Some("#ef4444")
        );
        assert_eq!(
            plan.edge_for(FlowchartEdgeKey::new(1))
                .expect("second occurrence")
                .edge_marker_color(false),
            Some("#2563eb")
        );
        assert_eq!(
            plan.edge("duplicate")
                .expect("legacy raw-id projection")
                .edge_marker_color(false),
            Some("#2563eb")
        );
    }

    #[test]
    fn terminal_typography_reuses_producer_and_keeps_html_base_variant() {
        use resources::{OperationWorkMeter, RenderResourcePolicy};
        let work = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        let edges = [
            edge("duplicate", &[], &["font-size:150%"]),
            edge("duplicate", &[], &["font-size:200%"]),
        ];
        let plan =
            FlowchartEdgeStylePlan::prepare(&IndexMap::new(), &edges, &[], false, false, &work)
                .unwrap()
                .with_typography_work_meter(Arc::clone(&work));
        let layout_base = text::TextStyle {
            font_size: 20.0,
            ..Default::default()
        };
        let key0 = FlowchartEdgeKey::new(0);
        let key1 = FlowchartEdgeKey::new(1);
        let measured0 = plan.edge_label_text_style_for(key0, &layout_base).unwrap();
        let measured1 = plan.edge_label_text_style_for(key1, &layout_base).unwrap();
        assert_eq!(measured0.as_ref().font_size, 30.0);
        assert_eq!(measured1.as_ref().font_size, 40.0);
        let probe_base = text::TextStyle {
            font_size: 16.0,
            ..Default::default()
        };
        let probe = plan.edge_label_text_style_for(key0, &probe_base).unwrap();
        assert_eq!(probe.as_ref().font_size, 24.0);
        drop(probe);
        let retained = work.prepared_text_retained_bytes();
        plan.bind_terminal_typography(&layout_base, false).unwrap();
        assert_eq!(work.prepared_text_retained_bytes(), retained);
        assert!(std::ptr::eq(
            measured0.as_ref(),
            plan.terminal_label_text_style(key0).unwrap()
        ));
        drop(measured0);
        drop(measured1);
        drop(plan);
        assert_eq!(work.prepared_text_retained_bytes(), 0);

        let plan =
            FlowchartEdgeStylePlan::prepare(&IndexMap::new(), &edges, &[], false, false, &work)
                .unwrap()
                .with_typography_work_meter(Arc::clone(&work));
        plan.edge_label_text_style_for(key0, &layout_base).unwrap();
        let render_base = text::TextStyle {
            font_size: 16.0,
            ..Default::default()
        };
        plan.bind_terminal_typography(&render_base, false).unwrap();
        assert_eq!(
            plan.terminal_label_text_style(key0).unwrap().font_size,
            24.0
        );
        assert_eq!(
            plan.occurrence(key0)
                .unwrap()
                .layout_typography
                .get()
                .unwrap()
                .style
                .font_size,
            30.0
        );
        drop(plan);
        assert_eq!(work.prepared_text_retained_bytes(), 0);
    }

    #[test]
    fn swimlane_terminal_typography_keeps_first_label_rect_declaration() {
        use resources::{OperationWorkMeter, RenderResourcePolicy};
        let work = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        ));
        let edges = [edge("edge", &[], &["font-size:150%", "font-size:200%"])];
        let plan =
            FlowchartEdgeStylePlan::prepare(&IndexMap::new(), &edges, &[], false, true, &work)
                .unwrap()
                .with_typography_work_meter(Arc::clone(&work));
        let base = text::TextStyle {
            font_size: 20.0,
            ..Default::default()
        };
        let key = FlowchartEdgeKey::new(0);
        let measured = plan.label_rect_text_style_for(key, &base).unwrap();
        assert_eq!(measured.as_ref().font_size, 30.0);
        plan.bind_terminal_typography(&base, true).unwrap();
        assert!(std::ptr::eq(
            measured.as_ref(),
            plan.terminal_label_text_style(key).unwrap()
        ));
    }

    #[test]
    fn edge_typography_obeys_retained_limit_without_svg_sidecar() {
        use resources::{OperationWorkMeter, RenderResourcePolicy, ResourceLimitId};
        let work = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxPreparedTextRetainedBytes, 1)
                .unwrap(),
        ));
        let edges = [edge("edge", &[], &["font-family:CallerFont"])];
        let plan =
            FlowchartEdgeStylePlan::prepare(&IndexMap::new(), &edges, &[], false, false, &work)
                .unwrap()
                .with_typography_work_meter(Arc::clone(&work));
        let base = text::TextStyle::default();
        let result = plan.edge_label_text_style_for(FlowchartEdgeKey::new(0), &base);
        assert!(
            matches!(result, Err(Error::ResourceLimitExceeded(ref error))
            if error.limit == "max_prepared_text_retained_bytes")
        );
        assert_eq!(work.prepared_text_retained_bytes(), 0);
    }

    #[test]
    fn empty_edge_does_not_reserve_terminal_typography() {
        use resources::{OperationWorkMeter, RenderResourcePolicy, ResourceLimitId};
        let work = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxPreparedTextRetainedBytes, 1)
                .unwrap(),
        ));
        let mut empty = edge("empty", &[], &["font-family:CallerFont"]);
        empty.label = None;
        let plan =
            FlowchartEdgeStylePlan::prepare(&IndexMap::new(), &[empty], &[], false, false, &work)
                .unwrap()
                .with_typography_work_meter(Arc::clone(&work));
        plan.bind_terminal_typography(&text::TextStyle::default(), false)
            .unwrap();
        assert!(plan.edge_occurrences[0].terminal_typography.get().is_none());
        assert_eq!(work.prepared_text_retained_bytes(), 0);
    }

    #[test]
    fn marker_color_uses_the_important_source_winner() {
        let class_defs = IndexMap::from([(
            "important".to_string(),
            vec!["stroke:#ef4444 !important".to_string()],
        )]);
        let edges = vec![edge("e1", &["important"], &["stroke:#2563eb"])];
        let meter = resources::OperationWorkMeter::new(
            resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        );
        let plan = FlowchartEdgeStylePlan::prepare(&class_defs, &edges, &[], false, false, &meter)
            .expect("prepare edge styles");

        assert_eq!(
            plan.edge("e1")
                .expect("prepared edge")
                .edge_marker_color(false),
            Some("#ef4444")
        );
    }

    #[test]
    fn edge_plan_preserves_classic_stroke_width_precedence_and_fails_closed_for_hand_drawn() {
        let class_defs =
            IndexMap::from([("wide".to_string(), vec!["stroke-width:8px".to_string()])]);
        let edges = vec![edge("e1", &["wide"], &[])];
        let classic_meter = resources::OperationWorkMeter::new(
            resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        );
        let classic =
            FlowchartEdgeStylePlan::prepare(&class_defs, &edges, &[], false, false, &classic_meter)
                .expect("prepare classic edge styles");

        assert_eq!(
            classic
                .edge_source_stroke_width_status_for(FlowchartEdgeKey::new(0))
                .expect("classic edge stroke-width status"),
            FlowchartSourceFacetStatus::Admitted
        );

        let hand_drawn_meter = resources::OperationWorkMeter::new(
            resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        );
        let hand_drawn = FlowchartEdgeStylePlan::prepare(
            &class_defs,
            &edges,
            &[],
            true,
            false,
            &hand_drawn_meter,
        )
        .expect("prepare hand-drawn edge styles");

        assert_eq!(
            hand_drawn
                .edge_source_stroke_width_status_for(FlowchartEdgeKey::new(0))
                .expect("hand-drawn edge stroke-width status"),
            FlowchartSourceFacetStatus::Absent
        );
    }

    #[test]
    fn link_style_absolute_stroke_width_sets_the_shaft_outset() {
        let model: FlowchartModel = serde_json::from_value(serde_json::json!({
            "nodes": [], "edges": [edge("e1", &[], &["stroke-width:9pt"])]
        }))
        .unwrap();
        let work = resources::OperationWorkMeter::new(
            resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        );
        let compatibility = FlowchartCompatibilityBinding::resolve(&serde_json::json!({}));
        let plan = FlowchartEdgeStylePlan::prepare(
            &IndexMap::new(),
            &model.edges,
            &[],
            false,
            false,
            &work,
        )
        .unwrap()
        .with_resolved_stroke_widths(&model, &compatibility, &work)
        .unwrap();
        assert_eq!(
            plan.stroke_outset_for(FlowchartEdgeKey::new(0)).unwrap(),
            Some(6.0)
        );
    }

    #[test]
    fn animation_resolution_uses_parsed_properties_instead_of_raw_substrings() {
        let class_defs = IndexMap::from([
            ("disabled".to_string(), vec!["animation:none".to_string()]),
            (
                "custom-token".to_string(),
                vec!["--animation-token:dash 2s linear".to_string()],
            ),
        ]);
        let mut explicit_speed = edge("explicit-speed", &[], &[]);
        explicit_speed.animate = Some(false);
        explicit_speed.animation = Some("fast".into());
        let mut generated_but_disabled = edge("generated-but-disabled", &[], &["animation:none"]);
        generated_but_disabled.animate = Some(true);
        let inline_animated = edge("inline-animated", &[], &["animation:dash 2s linear"]);
        let class_disabled = edge("class-disabled", &["disabled"], &[]);
        let custom_token = edge("custom-token", &["custom-token"], &[]);
        let shorthand_then_longhand = edge(
            "shorthand-then-longhand",
            &[],
            &["animation:dash 2s linear", "animation-name:none"],
        );
        let longhand_then_shorthand = edge(
            "longhand-then-shorthand",
            &[],
            &["animation-name:none", "animation:dash 2s linear"],
        );
        let meter = resources::OperationWorkMeter::new(
            resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        );

        let plan = FlowchartEdgeStylePlan::prepare(
            &class_defs,
            &[
                explicit_speed,
                generated_but_disabled,
                inline_animated,
                class_disabled,
                custom_token,
                shorthand_then_longhand,
                longhand_then_shorthand,
            ],
            &[],
            false,
            false,
            &meter,
        )
        .expect("prepare edge animations");

        let explicit_speed = plan.animation("explicit-speed").expect("explicit speed");
        assert_eq!(explicit_speed.class(), Some("edge-animation-fast"));
        assert!(explicit_speed.is_active());

        let generated_but_disabled = plan
            .animation("generated-but-disabled")
            .expect("source animation:none overrides generated class");
        assert_eq!(generated_but_disabled.class(), Some("edge-animation-fast"));
        assert!(!generated_but_disabled.is_active());

        let inline_animated = plan.animation("inline-animated").expect("inline animation");
        assert_eq!(inline_animated.class(), None);
        assert!(inline_animated.is_active());

        let class_disabled = plan
            .animation("class-disabled")
            .expect("disabled class animation");
        assert_eq!(class_disabled.class(), None);
        assert!(!class_disabled.is_active());

        let custom_token = plan
            .animation("custom-token")
            .expect("custom property is not animation");
        assert_eq!(custom_token.class(), None);
        assert!(!custom_token.is_active());

        assert!(
            !plan
                .animation("shorthand-then-longhand")
                .expect("later animation-name")
                .is_active()
        );
        assert!(
            plan.animation("longhand-then-shorthand")
                .expect("later animation shorthand")
                .is_active()
        );
    }

    #[test]
    fn animation_resolution_obeys_default_inline_order_and_important_priority() {
        let class_defs = IndexMap::from([(
            "important-disabled".to_string(),
            vec!["animation:none !important".to_string()],
        )]);
        let edges = [
            edge("default-active", &[], &[]),
            edge("inline-disabled", &[], &["animation:none"]),
            edge(
                "important-disabled",
                &["important-disabled"],
                &["animation:dash 2s linear"],
            ),
            edge(
                "important-reactivated",
                &["important-disabled"],
                &["animation-name:dash !important"],
            ),
        ];
        let meter = resources::OperationWorkMeter::new(
            resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        );

        let plan = FlowchartEdgeStylePlan::prepare(
            &class_defs,
            &edges,
            &["animation:default-edge 2s linear".to_string()],
            false,
            false,
            &meter,
        )
        .expect("prepare edge animation cascade");

        assert!(
            plan.animation("default-active")
                .expect("default animation")
                .is_active()
        );
        assert!(
            !plan
                .animation("inline-disabled")
                .expect("inline animation:none")
                .is_active()
        );
        assert!(
            !plan
                .animation("important-disabled")
                .expect("important class animation:none")
                .is_active()
        );
        assert!(
            plan.animation("important-reactivated")
                .expect("later important animation-name")
                .is_active()
        );
    }

    #[test]
    fn edge_style_work_budget_accepts_exact_and_rejects_short_one() {
        let class_defs = IndexMap::from([(
            "shared".to_string(),
            vec!["stroke:#ef4444,stroke-width:3px,color:#fff".to_string()],
        )]);
        let edges = vec![
            edge("e1", &["shared"], &["stroke:#2563eb"]),
            edge("e2", &["shared"], &["stroke:#16a34a"]),
        ];
        let unbounded = resources::OperationWorkMeter::new(
            resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        );
        FlowchartEdgeStylePlan::prepare(&class_defs, &edges, &[], false, false, &unbounded)
            .expect("measure exact edge style work");
        let exact = unbounded.used();
        assert!(exact > 0);

        let exact_meter = resources::OperationWorkMeter::new(
            resources::RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(resources::ResourceLimitId::MaxLayoutWorkUnits, exact)
                .expect("exact work limit"),
        );
        FlowchartEdgeStylePlan::prepare(&class_defs, &edges, &[], false, false, &exact_meter)
            .expect("exact work budget must succeed");
        assert_eq!(exact_meter.used(), exact);

        let short_meter = resources::OperationWorkMeter::new(
            resources::RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(resources::ResourceLimitId::MaxLayoutWorkUnits, exact - 1)
                .expect("short work limit"),
        );
        let error =
            FlowchartEdgeStylePlan::prepare(&class_defs, &edges, &[], false, false, &short_meter)
                .expect_err("short work budget must fail");
        let Error::ResourceLimitExceeded(error) = error else {
            panic!("expected structured resource rejection");
        };
        assert_eq!(error.limit, "max_layout_work_units");
        assert_eq!(error.actual, exact);
        assert_eq!(error.max, exact - 1);
        assert_eq!(short_meter.used(), exact - 1);
    }

    #[test]
    fn edge_and_swimlane_artifacts_share_identical_compiled_payloads() {
        let class_defs = IndexMap::from([(
            "shared".to_string(),
            vec!["stroke:#ef4444,stroke-width:3px".to_string()],
        )]);
        let edges = vec![
            edge("e1", &["shared"], &["opacity:0.5"]),
            edge("e2", &["shared"], &["opacity:0.5"]),
            edge("e3", &["shared"], &["opacity:0.75"]),
        ];
        let preparation_meter = resources::OperationWorkMeter::new(
            resources::RenderResourcePolicy::unbounded_for_trusted_input(),
        );
        let plan = FlowchartEdgeStylePlan::prepare(
            &class_defs,
            &edges,
            &["color:#111827".to_string()],
            false,
            true,
            &preparation_meter,
        )
        .expect("prepare edge styles");

        let first = plan.edges.get("e1").expect("first edge");
        let second = plan.edges.get("e2").expect("second edge");
        let third = plan.edges.get("e3").expect("third edge");
        assert!(Arc::ptr_eq(&first.artifact, &second.artifact));
        assert!(!Arc::ptr_eq(&first.artifact, &third.artifact));
        assert!(Arc::ptr_eq(
            first.label_rect.as_ref().expect("first Swimlane label"),
            second.label_rect.as_ref().expect("second Swimlane label"),
        ));
        assert!(Arc::ptr_eq(
            first.label_rect.as_ref().expect("first Swimlane label"),
            third.label_rect.as_ref().expect("third Swimlane label"),
        ));

        let projected = plan
            .edge_source_style_svg_bytes("e1")
            .expect("projected source style bytes");
        assert!(projected > 0);
        assert_eq!(
            projected,
            plan.edge_source_style_svg_bytes("e2")
                .expect("shared source style projection")
        );
    }
}
