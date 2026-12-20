//! Measured leaf shapes and edge labels shared by Flowchart graph adapters.

use std::sync::Arc;

#[cfg(any(
    feature = "layout-grid",
    feature = "layout-layered",
    feature = "layout-shoal-flat"
))]
use merman_model::families::flowchart::FlowSubgraph;
use merman_model::{
    families::flowchart::{
        render_graph::RenderEdge as FlowEdge, render_graph::RenderNode as FlowNode,
    },
    presentation::PresentationConfig,
};
#[cfg(any(
    feature = "layout-grid",
    feature = "layout-layered",
    feature = "layout-shoal-flat"
))]
use merman_render_core::text::TextMetrics;
use merman_render_core::{
    Result,
    config::ResolvedRootConfig,
    math::MathRenderer,
    mermaid_style::ParsedStyleDeclaration,
    text::{
        TextMeasurer, TextStyle, WrapMode, create_text_html::FlowchartLabelMetricsRequest,
        literal_label::FlowchartSvgWidthMode, measure_wrapped_markdown_with_inline_styles,
    },
};

use crate::{
    bpmn,
    class_style::{
        FlowchartClassDefinitions, FlowchartLabelDom, FlowchartStructuralLabelTypography,
    },
    layout_config::{FlowchartConfigView, FlowchartLayoutSettings},
    node_geometry::{
        LabelMinimum, NodeLayoutDimensionsRequest, configured_min_node_width,
        flowchart_node_svg_width_mode, label_min_width_with_value,
    },
    projection::{FlowchartEdgeKey, FlowchartRenderModelRef},
    style::{
        FlowchartEdgeStylePlan, FlowchartLayoutClassStyles, validate_measured_node_dimensions,
    },
    svg_label::{
        FlowchartSvgLabelOwner, FlowchartSvgLabelSidecarBuilder, FlowchartSvgWrapping,
        measure_flowchart_svg_label_for_layout_with_metrics_and_source_style,
        measure_flowchart_svg_label_for_layout_with_source_style,
        measure_flowchart_svg_label_for_layout_with_wrapping,
    },
};

use crate::theme::FlowchartPreparedTheme;
#[cfg(feature = "layout-shoal-flat")]
use crate::{
    node_geometry::PreparedFlowchartNodeGeometry,
    style::compiled::FlowchartNodeClassStyles,
    style::node::{
        RectangleRadiusSources, prepare_shoal_rectangle_radii, stroke::NodeStrokeClassStyles,
    },
};
#[cfg(feature = "layout-shoal-flat")]
use crate::{
    node_inventory::flowchart_node_theme_ordinals,
    shapes::FlowchartShape,
    style::{
        FlowchartTerminalForeground, FlowchartTerminalForegroundProvenance,
        flowchart_effective_node_class_names,
        node::{authored_fill_label_ink, label_over_node_fill},
    },
};

pub struct MeasuredLabel {
    pub width: f64,
    pub height: f64,
}

pub struct MeasuredNode {
    pub width: f64,
    pub height: f64,
    pub label: MeasuredLabel,
    #[cfg(feature = "layout-shoal-flat")]
    pub geometry: Option<PreparedFlowchartNodeGeometry>,
}

#[cfg(feature = "layout-shoal-flat")]
pub struct ShoalMeasuredNode {
    pub node: MeasuredNode,
    pub rectangle_radii: Option<(f64, f64)>,
    /// The effective authored stroke on the measured body used by native FitWidth.
    pub authored_stroke: Option<kurbo::Stroke>,
}

#[cfg(feature = "layout-shoal-flat")]
pub(crate) fn decision_dimensions(width: f64, height: f64, padding: f64) -> (f64, f64) {
    let (w, h) = (width + padding, height + padding);
    (w + 1.6 * h, w / 1.6 + h)
}

pub struct FlowchartMeasurement<'a> {
    model: FlowchartRenderModelRef<'a>,
    class_defs: &'a FlowchartClassDefinitions<'a>,
    effective_config: &'a PresentationConfig,
    root: Arc<ResolvedRootConfig>,
    min_node_width: f64,
    measurer: &'a dyn TextMeasurer,
    math_renderer: Option<&'a (dyn MathRenderer + Send + Sync)>,
    svg_label_sidecar: Option<&'a FlowchartSvgLabelSidecarBuilder>,
    edge_style_plan: &'a FlowchartEdgeStylePlan,
    #[cfg(feature = "layout-shoal-flat")]
    shoal_stroke_classes: std::cell::RefCell<NodeStrokeClassStyles<'a>>,
    #[cfg(feature = "layout-shoal-flat")]
    local_styles: std::cell::RefCell<FlowchartNodeClassStyles<'a>>,
    layout_styles: std::cell::RefCell<FlowchartLayoutClassStyles<'a>>,
    shoal_svg_node_wrapping: bool,
    #[cfg(feature = "layout-shoal-flat")]
    math_theme_ordinals: std::cell::OnceCell<rustc_hash::FxHashMap<&'a str, usize>>,
    #[cfg(feature = "layout-shoal-flat")]
    shoal_label_minimum: std::cell::OnceCell<LabelMinimum>,
    pub settings: Arc<FlowchartLayoutSettings>,
}

impl<'a> FlowchartMeasurement<'a> {
    pub fn new(
        model: FlowchartRenderModelRef<'a>,
        class_defs: &'a FlowchartClassDefinitions<'a>,
        effective_config: &'a PresentationConfig,
        measurer: &'a dyn TextMeasurer,
        math_renderer: Option<&'a (dyn MathRenderer + Send + Sync)>,
        svg_label_sidecar: Option<&'a FlowchartSvgLabelSidecarBuilder>,
        edge_style_plan: &'a FlowchartEdgeStylePlan,
    ) -> Self {
        let min_node_width = configured_min_node_width(effective_config);
        let (root, settings) = svg_label_sidecar
            .and_then(FlowchartSvgLabelSidecarBuilder::resolved_config)
            .map_or_else(
                || {
                    let root = Arc::new(ResolvedRootConfig::from_presentation(effective_config));
                    let settings = svg_label_sidecar.map_or_else(
                        || {
                            FlowchartConfigView::with_root(effective_config, &root)
                                .layout_settings()
                        },
                        |sidecar| sidecar.layout_settings(effective_config),
                    );
                    (root, Arc::new(settings))
                },
                |resolved| (Arc::clone(&resolved.root), Arc::clone(&resolved.settings)),
            );
        Self {
            model,
            class_defs,
            effective_config,
            root,
            min_node_width,
            measurer,
            math_renderer,
            svg_label_sidecar,
            edge_style_plan,
            #[cfg(feature = "layout-shoal-flat")]
            shoal_stroke_classes: std::cell::RefCell::new(NodeStrokeClassStyles::new(
                class_defs.source(),
            )),
            #[cfg(feature = "layout-shoal-flat")]
            local_styles: std::cell::RefCell::new(FlowchartNodeClassStyles::new(
                class_defs.source(),
            )),
            layout_styles: std::cell::RefCell::default(),
            shoal_svg_node_wrapping: false,
            #[cfg(feature = "layout-shoal-flat")]
            math_theme_ordinals: Default::default(),
            #[cfg(feature = "layout-shoal-flat")]
            shoal_label_minimum: Default::default(),
            settings,
        }
    }

    #[cfg(feature = "layout-shoal-flat")]
    pub fn with_shoal_svg_node_wrapping(mut self) -> Self {
        self.shoal_svg_node_wrapping = true;
        self
    }

    fn label_base_style(&self, mode: WrapMode) -> &TextStyle {
        if mode == WrapMode::HtmlLike {
            &self.settings.html_label_text_style
        } else {
            &self.settings.text_style
        }
    }

    #[cfg(feature = "layout-layered")]
    pub(crate) fn layered_spacing_scale(&self) -> f64 {
        self.svg_label_sidecar
            .and_then(FlowchartSvgLabelSidecarBuilder::native_density)
            .map_or(1.0, |density| {
                crate::layout_config::density_scales(density).1
            })
    }

    #[cfg(feature = "layout-shoal-flat")]
    pub fn subgraph_title(
        &self,
        group: &FlowSubgraph,
        index: usize,
        charge: impl FnMut(usize) -> Result<()>,
    ) -> Result<TextMetrics> {
        let label_type = group.label_type.as_deref().unwrap_or("text");
        let collapsed = self.model.is_subgraph_collapsed(&group.id);
        let mode = if collapsed {
            self.settings.node_wrap_mode
        } else {
            self.settings.cluster_wrap_mode
        };
        let max_width_px = if collapsed {
            Some(self.settings.wrapping_width)
        } else {
            (label_type == "markdown").then_some(self.settings.cluster_title_wrapping_width)
        };
        self.measure_subgraph_title(group, index, mode, max_width_px, charge)
    }

    #[cfg(feature = "layout-shoal-flat")]
    pub fn shoal_classic_group_size(
        &self,
        group: &FlowSubgraph,
        index: usize,
        work: &mut merman_render_core::layout_work::OperationLayoutWorkControl,
    ) -> Result<[Option<f64>; 2]> {
        let (classes, styles) = self.model.effective_subgraph_css(index, group);
        let class_defs = self.class_defs.source();
        if styles.is_empty()
            && (class_defs.is_empty()
                || (classes.is_empty() && !class_defs.contains_key("cluster")))
        {
            return Ok([None; 2]);
        }
        work.with_direct_meter(|meter| {
            Ok(self
                .local_styles
                .borrow_mut()
                .compile_group_with_meter(classes, styles, meter)?
                .rectangle_size)
        })
    }

    #[cfg(any(feature = "layout-grid", feature = "layout-layered"))]
    pub(crate) fn check_measurement<T>(&self, result: Result<T>) -> Result<T> {
        if let Some(labels) = self.svg_label_sidecar {
            labels.check_prepared_label_errors()?;
        }
        result
    }

    #[cfg(feature = "layout-grid")]
    pub(crate) fn grid_subgraph_title(
        &self,
        group: &FlowSubgraph,
        index: usize,
        charge: impl FnMut(usize) -> Result<()>,
    ) -> Result<TextMetrics> {
        // Grid uses createGraph's default measureGroupLabel and the normal labelHelper width.
        self.measure_subgraph_title(
            group,
            index,
            self.settings.node_wrap_mode,
            Some(self.settings.wrapping_width),
            charge,
        )
    }

    #[cfg(feature = "layout-layered")]
    pub(crate) fn layered_subgraph_title(
        &self,
        group: &FlowSubgraph,
        index: usize,
        charge: impl FnMut(usize) -> Result<()>,
    ) -> Result<TextMetrics> {
        let collapsed = self.model.is_subgraph_collapsed(&group.id);
        let mode = if collapsed {
            self.settings.node_wrap_mode
        } else {
            self.settings.cluster_wrap_mode
        };
        let max_width_px = (collapsed || group.label_type.as_deref() == Some("markdown"))
            .then_some(self.settings.wrapping_width);
        self.measure_subgraph_title(group, index, mode, max_width_px, charge)
    }

    #[cfg(any(
        feature = "layout-grid",
        feature = "layout-layered",
        feature = "layout-shoal-flat"
    ))]
    fn measure_subgraph_title(
        &self,
        group: &FlowSubgraph,
        index: usize,
        mode: WrapMode,
        max_width_px: Option<f64>,
        mut charge: impl FnMut(usize) -> Result<()>,
    ) -> Result<TextMetrics> {
        let title = self.model.subgraph_title_for_render(index, group);
        let label_type = group.label_type.as_deref().unwrap_or("text");
        let collapsed = self.model.is_subgraph_collapsed(&group.id);
        let (classes, styles) = self.model.effective_subgraph_css(index, group);
        let structural = collapsed
            .then(|| {
                FlowchartStructuralLabelTypography::prepare(
                    self.class_defs,
                    self.settings.edge_html_labels,
                    FlowchartLabelDom::node(
                        "collapsedGroup",
                        title,
                        label_type,
                        mode == WrapMode::HtmlLike,
                        self.root.look().is_hand_drawn(),
                    ),
                    &mut charge,
                )
            })
            .transpose()?;
        let base = self.label_base_style(mode);
        let parent = structural
            .as_ref()
            .map_or(std::borrow::Cow::Borrowed(base), |structural| {
                structural.apply_to_parent(std::borrow::Cow::Borrowed(base))
            });
        let cascade = self.layout_styles.borrow_mut().prepare(
            self.class_defs.source(),
            classes,
            styles,
            false,
            &mut charge,
        )?;
        let (mut style, _) = cascade.resolve(parent.as_ref(), |_| {}, &mut charge)?;
        if let Some(structural) = structural {
            structural.apply_to_content(&mut style.style);
        }
        #[cfg(feature = "layout-shoal-flat")]
        if self.shoal_svg_node_wrapping
            && !collapsed
            && mode == WrapMode::SvgLike
            && label_type == "markdown"
        {
            use merman_render_core::text::{
                inline_html::SvgTextEntityMode, measure_svg_markdown_word_lines,
                mermaid_markdown_to_wrapped_word_lines,
            };

            charge(title.len().div_ceil(64).max(1))?;
            let lines = mermaid_markdown_to_wrapped_word_lines(
                self.measurer,
                title,
                style.as_ref(),
                max_width_px,
                mode,
            );
            for line in &lines {
                charge(line.len().saturating_add(1))?;
            }
            let metrics = measure_svg_markdown_word_lines(
                self.measurer,
                &lines,
                style.as_ref(),
                SvgTextEntityMode::CreateTextSource,
            );
            charge(0)?;
            if let Some(labels) = self.svg_label_sidecar {
                labels.retain_shoal_svg_group_title(index, &group.id, style.as_ref(), lines)?;
            }
            return Ok(metrics);
        }
        #[cfg(feature = "layout-shoal-flat")]
        if self.shoal_svg_node_wrapping
            && mode == WrapMode::HtmlLike
            && style.terminal_foreground.is_none()
            && merman_render_core::math::contains_delimited_math(title)
            && let Some(ink) = self
                .svg_label_sidecar
                .and_then(FlowchartSvgLabelSidecarBuilder::prepared_math_title_ink)
        {
            let source = self.local_styles.borrow_mut().compile_with_charge(
                classes,
                styles,
                false,
                &mut charge,
            )?;
            style.terminal_foreground = authored_fill_label_ink(&source, ink).map(|ink| {
                FlowchartTerminalForeground::new(
                    ink,
                    FlowchartTerminalForegroundProvenance::ThemeTitle,
                )
            });
        }
        let mut metrics = measure_flowchart_svg_label_for_layout_with_source_style(
            self.svg_label_sidecar,
            Some(FlowchartSvgLabelOwner::SubgraphTitle(index)),
            Some(&group.id),
            FlowchartLabelMetricsRequest {
                measurer: self.measurer,
                raw_label: title,
                label_type,
                style: style.as_ref(),
                max_width_px,
                wrap_mode: mode,
                config: self.effective_config,
                math_renderer: self.math_renderer,
            },
            Some(&style),
            FlowchartSvgWidthMode::Bbox,
        );
        if collapsed && mode == WrapMode::HtmlLike && self.settings.edge_html_labels {
            self.layout_styles.borrow_mut().apply_box_metrics(
                self.class_defs.source(),
                classes,
                (title, label_type, style.font_size),
                &mut metrics,
                &mut charge,
            )?;
        }
        Ok(metrics)
    }

    #[cfg(feature = "layout-grid")]
    pub(crate) fn grid_edge_label(
        &self,
        edge: &FlowEdge,
        key: FlowchartEdgeKey,
    ) -> Result<Option<MeasuredLabel>> {
        let Some(label) = self
            .model
            .edge_label_for_render(key.semantic_index(), edge)
            .filter(|label| !label.is_empty())
        else {
            return Ok(None);
        };
        // Grid turns an edge label into its own labelRect node. It inherits node label mode and
        // wrapping width. The helper has no labelType field or ordinary edge-label padding.
        let mode = self.settings.node_wrap_mode;
        let html_class_defs = (mode == WrapMode::HtmlLike && self.settings.edge_html_labels)
            .then_some(self.class_defs);
        let style = self.edge_style_plan.grid_label_rect_text_style_for(
            key,
            self.label_base_style(mode),
            mode,
            html_class_defs,
        )?;
        let metrics_style = if mode == WrapMode::SvgLike {
            self.edge_style_plan
                .grid_label_rect_svg_bbox_style(key, style.as_ref())?
        } else {
            std::borrow::Cow::Borrowed(style.as_ref())
        };
        let metrics = measure_flowchart_svg_label_for_layout_with_metrics_and_source_style(
            self.svg_label_sidecar,
            Some(FlowchartSvgLabelOwner::Edge(key.semantic_index())),
            Some(edge.id.as_str()),
            FlowchartLabelMetricsRequest {
                measurer: self.measurer,
                raw_label: label,
                label_type: "text",
                style: style.as_ref(),
                max_width_px: Some(self.settings.wrapping_width),
                wrap_mode: mode,
                config: self.effective_config,
                math_renderer: self.math_renderer,
            },
            &metrics_style,
            Some(&style),
            FlowchartSvgWidthMode::Bbox,
        );
        Ok(Some(MeasuredLabel {
            width: metrics.width.max(0.1),
            height: metrics.height.max(0.1),
        }))
    }

    pub fn node(
        &self,
        node: &FlowNode,
        owner: FlowchartSvgLabelOwner,
        direction: &str,
        charge: impl FnMut(usize) -> Result<()>,
    ) -> Result<MeasuredNode> {
        self.node_with_style_observer(
            node,
            owner,
            direction,
            (LabelMinimum::Mermaid, None),
            charge,
            |_| {},
        )
    }

    #[cfg(feature = "layout-shoal-flat")]
    pub fn shoal_node(
        &self,
        node: &FlowNode,
        owner: FlowchartSvgLabelOwner,
        direction: &str,
        shape: FlowchartShape,
        (theme, fit_width): (&FlowchartPreparedTheme, bool),
        mut charge: impl FnMut(usize) -> Result<()>,
    ) -> Result<ShoalMeasuredNode> {
        let rectangle = matches!(
            shape,
            FlowchartShape::Process | FlowchartShape::RoundedRectangle
        );
        let native = theme.native.is_some();
        let agentflow = self.model.keyword == "agentflow-beta";
        let minimum = self
            .shoal_label_minimum
            .get_or_init(|| LabelMinimum::shoal_flowchart(self.effective_config, true, agentflow))
            .with_native_decision(native);
        let mut radii = RectangleRadiusSources::default();
        let mut measured = self.node_with_style_observer(
            node,
            owner,
            direction,
            (minimum, Some(theme)),
            &mut charge,
            |declaration| {
                if rectangle {
                    radii.observe(declaration);
                }
            },
        )?;
        let authored_stroke = if native && fit_width {
            self.shoal_node_stroke(node, shape, &theme.compatibility, &mut charge)?
        } else {
            None
        };
        let rectangle_radii = if rectangle {
            prepare_shoal_rectangle_radii(shape, radii, theme, &self.root, self.class_defs, charge)?
        } else {
            None
        };
        if native && shape == FlowchartShape::Diamond {
            (measured.width, measured.height) = decision_dimensions(
                measured.label.width,
                measured.label.height,
                self.settings.node_padding,
            );
            validate_measured_node_dimensions(&node.id, measured.width, measured.height)?;
        } else if native
            && agentflow
            && shape == FlowchartShape::LeanRight
            && node.classes.iter().any(|class| class == "af-kind-input")
            && !self
                .effective_config
                .explicit_config_owns_path("flowchart.padding")
        {
            // The lean shape reserves one padding unit across both ends of the label.
            // Give each end a full unit and preserve the horizontal room inside the slant.
            let extra = self.settings.node_padding.max(0.0);
            measured.width += extra;
            measured.height += extra;
            validate_measured_node_dimensions(&node.id, measured.width, measured.height)?;
        }
        Ok(ShoalMeasuredNode {
            node: measured,
            rectangle_radii,
            authored_stroke,
        })
    }

    #[cfg(feature = "layout-shoal-flat")]
    fn shoal_node_stroke(
        &self,
        node: &FlowNode,
        shape: FlowchartShape,
        compatibility: &crate::theme::FlowchartCompatibilityBinding,
        mut charge: impl FnMut(usize) -> Result<()>,
    ) -> Result<Option<kurbo::Stroke>> {
        let defs = self.class_defs.source();
        if defs.is_empty() && node.styles.is_empty() {
            return Ok(None);
        }
        let local = self.local_styles.borrow_mut().compile_with_charge(
            &node.classes,
            &node.styles,
            true,
            &mut charge,
        )?;
        self.shoal_stroke_classes
            .borrow_mut()
            .shoal_pen(node, shape, &local, compatibility, charge)
    }

    fn node_with_style_observer(
        &self,
        node: &FlowNode,
        owner: FlowchartSvgLabelOwner,
        direction: &str,
        (minimum, theme): (LabelMinimum, Option<&FlowchartPreparedTheme>),
        mut charge: impl FnMut(usize) -> Result<()>,
        observe_style: impl FnMut(&ParsedStyleDeclaration<'_>),
    ) -> Result<MeasuredNode> {
        let raw_label = self.model.node_label_for_render(node).unwrap_or(&node.id);
        let shape = node.layout_shape.as_deref().unwrap_or("squareRect");
        let label_type = node.label_type.as_deref().unwrap_or("text");
        let wrapping = FlowchartSvgWrapping::for_node(
            self.shoal_svg_node_wrapping
                && self.settings.node_wrap_mode == WrapMode::SvgLike
                && label_type != "markdown"
                && matches!(owner, FlowchartSvgLabelOwner::Node(_))
                && !node.is_subgraph_anchor(),
            shape,
        );
        let wrapping_width = if wrapping == FlowchartSvgWrapping::Uax14 {
            // Use the same width floor as SVG emission for the adopted policy.
            self.settings.wrapping_width.max(1.0)
        } else {
            self.settings.wrapping_width
        };
        let wrapping_width = bpmn::wrapping_width(node.layout_shape.as_deref(), wrapping_width);
        let look = self.root.look();
        let label_dom = FlowchartLabelDom::node(
            shape,
            raw_label,
            label_type,
            self.settings.node_wrap_mode == WrapMode::HtmlLike,
            look.is_hand_drawn(),
        );
        let structural = FlowchartStructuralLabelTypography::prepare(
            self.class_defs,
            self.settings.edge_html_labels,
            label_dom,
            &mut charge,
        )?;
        let node_base = self.label_base_style(self.settings.node_wrap_mode);
        let node_parent = structural.apply_to_parent(std::borrow::Cow::Borrowed(node_base));
        let cascade = self.layout_styles.borrow_mut().prepare(
            self.class_defs.source(),
            &node.classes,
            &node.styles,
            true,
            &mut charge,
        )?;
        let (mut node_text_style, rectangle_size) =
            cascade.resolve(node_parent.as_ref(), observe_style, &mut charge)?;
        structural.apply_to_content(&mut node_text_style.style);
        #[cfg(not(feature = "layout-shoal-flat"))]
        let _ = theme;
        #[cfg(feature = "layout-shoal-flat")]
        if let Some(theme) = theme
            && self.settings.node_wrap_mode == WrapMode::HtmlLike
            && self.svg_label_sidecar.is_some()
            && raw_label.contains("$$")
            && node_text_style.terminal_foreground.is_none()
        {
            node_text_style.terminal_foreground = self.math_node_foreground(
                node,
                FlowchartShape::resolve(shape),
                structural.foreground.as_ref(),
                theme,
                &mut charge,
            )?;
        }
        let svg_width_mode = flowchart_node_svg_width_mode(
            raw_label,
            label_type,
            self.settings.node_wrap_mode,
            shape,
        );
        let mut metrics = measure_flowchart_svg_label_for_layout_with_wrapping(
            self.svg_label_sidecar,
            Some(owner),
            Some(node.id.as_str()),
            FlowchartLabelMetricsRequest {
                measurer: self.measurer,
                raw_label,
                label_type,
                style: node_text_style.as_ref(),
                max_width_px: Some(wrapping_width),
                wrap_mode: self.settings.node_wrap_mode,
                config: self.effective_config,
                math_renderer: self.math_renderer,
            },
            Some(&node_text_style),
            svg_width_mode,
            wrapping,
        );
        if self.settings.node_wrap_mode == WrapMode::HtmlLike && self.settings.edge_html_labels {
            self.layout_styles.borrow_mut().apply_box_metrics(
                self.class_defs.source(),
                &node.classes,
                (raw_label, label_type, node_text_style.font_size),
                &mut metrics,
                &mut charge,
            )?;
        }

        metrics = metrics.with_label_min_width(
            raw_label,
            label_min_width_with_value(
                raw_label,
                node.layout_shape.as_deref(),
                LabelMinimum::dimension_floor(
                    self.effective_config,
                    self.min_node_width,
                    theme.is_some_and(|theme| theme.native.is_some())
                        // Along a flat row these widths add to the flow depth. Vertical
                        // ranks and compound scopes use box width for branch and boundary
                        // clearance, including clearance from narrower sibling boxes.
                        && matches!(direction, "LR" | "RL")
                        && self.model.subgraphs.is_empty()
                        && self.settings.node_wrap_mode != WrapMode::HtmlLike
                        && crate::shapes::is_flowchart_process_shape(shape),
                    self.model.keyword == "agentflow-beta",
                ),
                minimum,
            ),
            None,
        );
        let label = MeasuredLabel {
            width: metrics.width,
            height: metrics.height,
        };
        let ((width, height), _geometry) = NodeLayoutDimensionsRequest {
            layout_shape: node.layout_shape.as_deref(),
            layout_direction: direction,
            metrics,
            has_label: !raw_label.is_empty(),
            wrapping_width,
            node_constraint: node.constraint.as_deref(),
            padding: self.settings.node_padding,
            look_is_neo: look.is_neo(),
            state_padding: self.settings.state_padding,
            node_icon: node.icon.as_deref(),
            node_img: node.img.as_deref(),
            node_pos: node.pos.as_deref(),
            node_asset_width: node.asset_width,
            node_asset_height: node.asset_height,
        }
        .measure(
            rectangle_size,
            look.is_hand_drawn(),
            self.svg_label_sidecar.map(|builder| (builder, owner)),
            charge,
        )?;

        validate_measured_node_dimensions(&node.id, width, height)?;
        Ok(MeasuredNode {
            width,
            height,
            label,
            #[cfg(feature = "layout-shoal-flat")]
            geometry: _geometry,
        })
    }

    #[cfg(feature = "layout-shoal-flat")]
    fn math_node_foreground(
        &self,
        node: &FlowNode,
        shape: Option<FlowchartShape>,
        structural: Option<&crate::class_style::FlowchartStructuralFontSource>,
        theme: &FlowchartPreparedTheme,
        mut charge: impl FnMut(usize) -> Result<()>,
    ) -> Result<Option<FlowchartTerminalForeground>> {
        use FlowchartTerminalForegroundProvenance::{AssignedClass, ThemeNode};

        if let Some(authored) = structural {
            return Ok(Some(FlowchartTerminalForeground::new(
                authored.declaration.value(),
                AssignedClass,
            )));
        }
        let mut ordinal = None;
        if theme
            .native
            .as_ref()
            .is_some_and(|native| native.uses_node_ordinal_palette())
        {
            if self.math_theme_ordinals.get().is_none() {
                charge(self.model.semantic.nodes.len())?;
                charge(self.model.semantic.subgraphs.len())?;
            }
            let ordinals = self.math_theme_ordinals.get_or_init(|| {
                flowchart_node_theme_ordinals(
                    &self.model.semantic.nodes,
                    &self.model.semantic.subgraphs,
                    self.model.render_context,
                    false,
                )
            });
            ordinal = ordinals.get(node.id.as_str()).copied();
        }
        let role_ink = theme
            .native
            .as_ref()
            .and_then(|native| native.node_colors(shape, ordinal, &node.classes))
            .map(|(_, ink)| ink.to_string());
        let default_ink = role_ink
            .as_deref()
            .unwrap_or(&theme.compatibility.node_text_color);
        let class_defs = self.class_defs.source();
        let classes = flowchart_effective_node_class_names(class_defs, &node.classes);
        if label_over_node_fill(shape)
            && (!node.styles.is_empty() || classes.clone().next().is_some())
        {
            let source = self.local_styles.borrow_mut().compile_with_charge(
                &node.classes,
                &node.styles,
                true,
                &mut charge,
            )?;
            if let Some(ink) = authored_fill_label_ink(&source, default_ink) {
                return Ok(Some(FlowchartTerminalForeground::new(ink, ThemeNode)));
            }
        }
        Ok(role_ink.map(|ink| FlowchartTerminalForeground::new(&ink, ThemeNode)))
    }

    pub fn edge_label(
        &self,
        edge: &FlowEdge,
        key: FlowchartEdgeKey,
    ) -> Result<Option<MeasuredLabel>> {
        self.measure_edge_label(edge, key, false).map(|label| {
            label.map(|label| MeasuredLabel {
                width: label.width.max(1.0),
                height: label.height.max(1.0),
            })
        })
    }

    #[cfg(feature = "layout-layered")]
    pub(crate) fn layered_edge_label(
        &self,
        edge: &FlowEdge,
        key: FlowchartEdgeKey,
    ) -> Result<Option<MeasuredLabel>> {
        self.measure_edge_label(edge, key, true)
    }

    fn measure_edge_label(
        &self,
        edge: &FlowEdge,
        key: FlowchartEdgeKey,
        reserve_nonblank_only: bool,
    ) -> Result<Option<MeasuredLabel>> {
        let owner = FlowchartSvgLabelOwner::Edge(key.semantic_index());
        let label_text = self
            .model
            .edge_label_for_render(key.semantic_index(), edge)
            .unwrap_or_default();
        let label_type = edge.label_type.as_deref().unwrap_or("text");
        if label_text.is_empty() {
            return Ok(None);
        }

        let edge_parent = self.label_base_style(self.settings.edge_wrap_mode);
        let edge_text_style = self
            .edge_style_plan
            .edge_label_text_style_for(key, edge_parent)?;
        let metrics =
            if label_type == "markdown" && self.settings.edge_wrap_mode != WrapMode::HtmlLike {
                measure_wrapped_markdown_with_inline_styles(
                    self.measurer,
                    label_text,
                    edge_text_style.as_ref(),
                    Some(self.settings.edge_label_wrapping_width),
                    self.settings.edge_wrap_mode,
                )
            } else if self.settings.edge_wrap_mode == WrapMode::SvgLike {
                measure_flowchart_svg_label_for_layout_with_metrics_and_source_style(
                    self.svg_label_sidecar,
                    Some(owner),
                    Some(edge.id.as_str()),
                    FlowchartLabelMetricsRequest {
                        measurer: self.measurer,
                        raw_label: label_text,
                        label_type,
                        // Mermaid wraps the temporary SVG text before applying `labelStyle`.
                        style: edge_parent,
                        max_width_px: Some(self.settings.edge_label_wrapping_width),
                        wrap_mode: self.settings.edge_wrap_mode,
                        config: self.effective_config,
                        math_renderer: self.math_renderer,
                    },
                    edge_text_style.as_ref(),
                    Some(&edge_text_style),
                    FlowchartSvgWidthMode::Bbox,
                )
            } else {
                measure_flowchart_svg_label_for_layout_with_source_style(
                    self.svg_label_sidecar,
                    Some(owner),
                    Some(edge.id.as_str()),
                    FlowchartLabelMetricsRequest {
                        measurer: self.measurer,
                        raw_label: label_text,
                        label_type,
                        style: edge_text_style.as_ref(),
                        max_width_px: Some(self.settings.edge_label_wrapping_width),
                        wrap_mode: self.settings.edge_wrap_mode,
                        config: self.effective_config,
                        math_renderer: self.math_renderer,
                    },
                    Some(&edge_text_style),
                    FlowchartSvgWidthMode::Bbox,
                )
            };

        if reserve_nonblank_only
            && merman_render_core::text::trim_ecmascript_whitespace(label_text).is_empty()
        {
            return Ok(None);
        }
        // The SVG label's background extends its measured ink by two units on each side.
        let (width, height) = if self.settings.edge_html_labels {
            (metrics.width, metrics.height)
        } else {
            (metrics.width + 4.0, metrics.height + 4.0)
        };

        Ok(Some(MeasuredLabel { width, height }))
    }
}
