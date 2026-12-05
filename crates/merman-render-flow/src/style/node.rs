//! Source CSS and native defaults for node SVG.

use std::{fmt::Write as _, sync::Arc};

use merman_render_core::{
    Result, mermaid_style,
    resources::{OperationWorkMeter, PreparedTextRetainedReservation},
    theme_svg::edge_label_background::{adaptive_text_ink, literal_fill},
};
use merman_theme_contract::v2::Color;

#[cfg(feature = "layout-shoal-flat")]
#[cfg(test)]
use merman_model::presentation::PresentationConfig;

#[cfg(feature = "layout-shoal-flat")]
use super::style_priority_can_replace;
use super::{
    compiled::{FlowchartCompiledStyles, FlowchartNodeClassStyles},
    flowchart_split_mermaid_style_decls,
};
use crate::node_body::RectangleStyle;
#[cfg(feature = "layout-shoal-flat")]
use crate::theme::FlowchartPreparedTheme;
use crate::{
    bpmn::BpmnShape,
    class_style::{FlowchartClassDefinitions, FlowchartStructuralLabelTypography},
    layout_config::FlowchartRenderConfig,
    shapes::FlowchartShape,
    svg_label::FlowchartNodeSourceTypography,
    theme::{FlowchartCompatibilityBinding, FlowchartNativeStyle},
};

#[cfg(feature = "canonical-edge-paint")]
pub(crate) mod stroke;

pub(crate) fn node_wrapper_class_base(shape: &str) -> &'static str {
    if shape == "imageSquare" {
        "image-shape default"
    } else if shape.starts_with("icon") {
        "icon-shape default"
    } else {
        "node default"
    }
}

pub(crate) fn node_wrapper_class_for_look(base: &str, hand_drawn: bool) -> &str {
    if hand_drawn {
        match base {
            "node default" => "rough-node default",
            "node" => "rough-node",
            _ => base,
        }
    } else {
        base
    }
}

pub(crate) fn node_wrapper_assigned_classes<'a>(
    shape: &str,
    classes: &'a [String],
) -> &'a [String] {
    // The start/stop writers consume their source style separately from the wrapper.
    match shape {
        "sm-circ" | "small-circle" | "start" | "fr-circ" | "framed-circle" | "stop" => &[],
        _ => classes,
    }
}

#[derive(Debug)]
pub struct PreparedNodeTerminal {
    pub source_text_style: Arc<FlowchartNodeSourceTypography>,
    pub source: FlowchartCompiledStyles,
    pub(crate) has_structural_label_foreground: bool,
    pub(crate) has_structural_fill: bool,
    pub rough_group_style: String,
    pub selection: PreparedNodeSelection,
}

#[derive(Debug)]
pub struct PreparedNodeSelection {
    pub junction_style: Option<String>,
    native_fill: Option<PreparedNativeNodeFill>,
    agentflow_border: Option<String>,
    collapsed_agentflow: bool,
    pub stroke_width: f32,
    pub native_radius: Option<f32>,
    pub source_radii: [Option<f64>; 2],
    pub configured_radius: Option<f64>,
    pub native_label_color: Option<String>,
}

/// Native fill shares the shape style buffer.
#[derive(Debug)]
struct PreparedNativeNodeFill {
    inline_style: String,
    declaration_start: usize,
    _reservation: PreparedTextRetainedReservation,
}

const HEX_COLOR_MAX_BYTES: usize = "#RRGGBBAA".len();

fn node_paint_buffer(capacity: usize) -> Result<String> {
    let mut buffer = String::new();
    buffer.try_reserve_exact(capacity).map_err(|_| {
        merman_render_core::Error::LayoutAllocationFailed {
            backend: "flowchart",
        }
    })?;
    Ok(buffer)
}

fn node_paint_color(color: Color) -> Result<String> {
    let mut buffer = node_paint_buffer(HEX_COLOR_MAX_BYTES)?;
    let _ = write!(buffer, "{color}");
    Ok(buffer)
}

impl PreparedNativeNodeFill {
    const FILL_PREFIX: &str = "fill:";

    fn new(source_style: &str, fill: Color, work: &Arc<OperationWorkMeter>) -> Result<Self> {
        let separator = if source_style.is_empty() { "" } else { ";" };
        let fill_prefix = Self::FILL_PREFIX;
        let additional = separator.len() + fill_prefix.len() + HEX_COLOR_MAX_BYTES;
        let capacity = source_style.len().saturating_add(additional);
        work.charge(capacity.div_ceil(64))?;
        let reservation = work.reserve_prepared_text_retained_bytes(capacity)?;
        let mut inline_style = node_paint_buffer(capacity)?;
        let _ = write!(inline_style, "{source_style}{separator}{fill_prefix}{fill}");
        Ok(Self {
            inline_style,
            declaration_start: source_style.len() + separator.len(),
            _reservation: reservation,
        })
    }

    fn declaration(&self) -> &str {
        &self.inline_style[self.declaration_start..]
    }

    fn fill(&self) -> &str {
        &self.declaration()[Self::FILL_PREFIX.len()..]
    }
}

/// Structural selectors can own a native terminal without joining its source transport.
#[derive(Default)]
struct NodeSourcePaint {
    fill: bool,
    stroke: bool,
    stroke_width: bool,
    radius: bool,
}

impl NodeSourcePaint {
    fn prepare_shape(
        shape: Option<FlowchartShape>,
        class_defs: &FlowchartClassDefinitions<'_>,
        html_labels: bool,
        hand_drawn: bool,
        work: &OperationWorkMeter,
    ) -> Result<Self> {
        let mut owners = Self::default();
        let Some(shape) = shape else {
            return Ok(owners);
        };
        let (bpmn_shape, native_rectangle) = match shape {
            FlowchartShape::Process | FlowchartShape::RoundedRectangle => (None, !hand_drawn),
            FlowchartShape::Diamond
            | FlowchartShape::Circle
            | FlowchartShape::DoubleCircle
            | FlowchartShape::LeanLeft
            | FlowchartShape::LeanRight
            | FlowchartShape::Trapezoid
            | FlowchartShape::InvertedTrapezoid
            | FlowchartShape::Subroutine
            | FlowchartShape::Text => (None, false),
            FlowchartShape::Bpmn(shape)
                if shape.event_rings().is_some() || shape == BpmnShape::Annotation =>
            {
                (Some(shape), false)
            }
            _ => return Ok(owners),
        };
        // Hand-drawn paths carry their own paint attributes. BPMN retains native primitives.
        let rough_paths = hand_drawn && bpmn_shape.is_none();
        // The normal .node primitive rules specify fill/stroke/width, blocking inheritance.
        // Hand-drawn wrappers use .rough-node, so native BPMN paint may inherit.
        let inherits_paint = hand_drawn && !rough_paths;
        let inherits_width =
            inherits_paint && bpmn_shape.is_none_or(|shape| shape.event_rings().is_none());
        let body_class = bpmn_shape.map(|shape| {
            if shape.event_rings().is_some() {
                "bpmn-event-body"
            } else {
                "bpmn-annotation-body"
            }
        });

        // Every rendered node lies below root/nodes groups. SVG classDef selectors directly
        // reach these native rect/circle/polygon/path terminals. HTML `>*` selects ancestor groups,
        // except for the BPMN body's direct ring/bracket children. Terminal classes do not
        // select themselves. Keep the projections bounded to the audited native writers.
        let text_wrapper = (shape == FlowchartShape::Text)
            .then_some(if hand_drawn { "rough-node" } else { "node" })
            .filter(|_| html_labels || !hand_drawn);
        let classes = ["root", "nodes"]
            .into_iter()
            .chain(
                bpmn_shape
                    .into_iter()
                    .flat_map(|shape| shape.classes().split_ascii_whitespace()),
            )
            .map(|class| (class, !html_labels))
            .chain(body_class.map(|class| (class, true)))
            .chain(text_wrapper.map(|class| (class, true)));
        for (class, direct_terminal) in classes {
            work.charge(1)?;
            let Some(shell) =
                class_defs.prepare_shell(class, |units| work.charge(units).map_err(Into::into))?
            else {
                continue;
            };
            let paint = &shell.paint;
            for (applies, owner) in [
                (
                    (paint.fill || (shape == FlowchartShape::Text && shell.resets_properties))
                        && (direct_terminal || inherits_paint),
                    &mut owners.fill,
                ),
                (
                    (paint.stroke || shell.resets_properties)
                        && (direct_terminal || inherits_paint),
                    &mut owners.stroke,
                ),
                // BPMN rings retain a fixed terminal width even under .rough-node.
                (
                    paint.stroke_width && (direct_terminal || inherits_width),
                    &mut owners.stroke_width,
                ),
                // rx/ry do not inherit and only round native Process/RoundedRectangle rects.
                (
                    paint.radius && direct_terminal && native_rectangle,
                    &mut owners.radius,
                ),
            ] {
                *owner |= applies;
            }
        }
        Ok(owners)
    }
}

fn configured_rectangle_radius(
    compatibility: &FlowchartCompatibilityBinding,
    owns_radius: bool,
) -> Option<f64> {
    (compatibility.look.is_neo() && compatibility.node_corner_radius_configured && owns_radius)
        .then_some(compatibility.node_corner_radius)
}

fn native_rectangle_radius(
    shape: Option<FlowchartShape>,
    source_owns_radius: bool,
    native_radius: f64,
) -> Option<f32> {
    (matches!(
        shape,
        Some(FlowchartShape::Process | FlowchartShape::RoundedRectangle)
    ) && !source_owns_radius)
        .then_some(native_radius as f32)
}

#[cfg(feature = "layout-shoal-flat")]
#[derive(Default)]
pub(crate) struct RectangleRadiusSources {
    axes: [Option<(Option<f64>, bool)>; 2],
    resets_geometry: bool,
}

#[cfg(feature = "layout-shoal-flat")]
impl RectangleRadiusSources {
    pub(crate) fn observe(&mut self, declaration: &mermaid_style::ParsedStyleDeclaration<'_>) {
        let slot = match declaration.property() {
            "rx" => &mut self.axes[0],
            "ry" => &mut self.axes[1],
            "all" => {
                self.resets_geometry = true;
                return;
            }
            _ => return,
        };
        if slot.is_none_or(|(_, important)| {
            style_priority_can_replace(important, || declaration.important())
        }) {
            *slot = Some((declaration.svg_number_or_px(), declaration.important()));
        }
    }

    fn into_radii(self) -> Option<[Option<f64>; 2]> {
        if self.resets_geometry {
            return None;
        }
        let axis = |winner: Option<(Option<f64>, bool)>| match winner {
            None => Some(None),
            Some((value, _)) => value.map(Some),
        };
        Some([axis(self.axes[0])?, axis(self.axes[1])?])
    }
}

#[cfg(feature = "layout-shoal-flat")]
pub(crate) fn prepare_shoal_rectangle_radii(
    shape: FlowchartShape,
    sources: RectangleRadiusSources,
    theme: &FlowchartPreparedTheme,
    root: &merman_render_core::config::ResolvedRootConfig,
    class_defs: &FlowchartClassDefinitions<'_>,
    mut charge: impl FnMut(usize) -> Result<()>,
) -> Result<Option<(f64, f64)>> {
    let compatibility = &theme.compatibility;
    if compatibility.look.is_hand_drawn()
        || !matches!(
            shape,
            FlowchartShape::Process | FlowchartShape::RoundedRectangle
        )
        || root.has_theme_css()
    {
        return Ok(None);
    }
    let Some(source_radii) = sources.into_radii() else {
        return Ok(None);
    };
    let has_source_radius = source_radii.iter().any(Option::is_some);
    if theme.native.is_none() && !has_source_radius {
        return Ok(None);
    }
    if !compatibility.html_labels && source_radii.iter().any(Option::is_none) {
        for class in ["root", "nodes"] {
            if class_defs
                .prepare_shell(class, &mut charge)?
                .is_some_and(|shell| shell.paint.radius || shell.resets_properties)
            {
                return Ok(None);
            }
        }
    }
    let style = RectangleStyle {
        source_radii,
        native_radius: theme.native.as_ref().and_then(|native| {
            native_rectangle_radius(Some(shape), has_source_radius, native.form.radius)
                .map(f64::from)
        }),
        configured_radius: configured_rectangle_radius(
            compatibility,
            root.explicit().theme_radius(),
        ),
        effect_filter_style: "",
    };
    let fallback = match shape {
        FlowchartShape::Process => style.process_radius(),
        FlowchartShape::RoundedRectangle => style.rounded_radius(compatibility),
        _ => unreachable!("only rectangle bodies have radii"),
    };
    let [rx, ry] = style.radii_with_fallback(fallback);
    let rx = rx.or(ry).unwrap_or_default();
    let ry = ry.unwrap_or(rx);
    Ok(
        if ![rx, ry]
            .into_iter()
            .all(|radius| radius.is_finite() && radius >= 0.0)
        {
            None
        } else if rx == 0.0 || ry == 0.0 {
            Some((0.0, 0.0))
        } else {
            Some((rx, ry))
        },
    )
}

impl PreparedNodeSelection {
    fn local_radii(
        &self,
        shape: Option<FlowchartShape>,
        compatibility: &FlowchartCompatibilityBinding,
    ) -> Option<[f64; 2]> {
        let style = RectangleStyle {
            source_radii: self.source_radii,
            native_radius: self.native_radius.map(f64::from),
            configured_radius: self.configured_radius,
            effect_filter_style: "",
        };
        let fallback = match shape {
            Some(FlowchartShape::Process) => style.process_radius(),
            Some(FlowchartShape::RoundedRectangle) => {
                let radius = style.rounded_radius(compatibility).or_else(|| {
                    mermaid_style::parse_svg_number_or_px(
                        compatibility.rounded_rect_radius.as_str()?,
                    )
                });
                if radius.is_none()
                    && compatibility.rounded_rect_radius_truthy
                    && self.source_radii.iter().any(Option::is_none)
                {
                    return None;
                }
                radius
            }
            _ => return Some([0.0; 2]),
        };
        let [rx, ry] = style.radii_with_fallback(fallback);
        let rx = rx.or(ry).unwrap_or_default();
        let radii = [rx, ry.unwrap_or(rx)];
        radii
            .into_iter()
            .all(|radius| radius.is_finite() && radius >= 0.0)
            .then_some(radii)
    }

    fn prepare(ctx: &NodeSelectionInputs<'_>, source: &FlowchartCompiledStyles) -> Self {
        let compatibility = ctx.compatibility;
        let width = source.admitted_stroke_width_value().or_else(|| {
            ctx.node_stroke_width_config_override
                .then_some(compatibility.node_stroke_width)
        });
        Self {
            junction_style: None,
            native_fill: None,
            agentflow_border: None,
            collapsed_agentflow: ctx.collapsed_agentflow,
            stroke_width: width.unwrap_or(1.3),
            native_radius: None,
            source_radii: source.rectangle_source_radii(),
            configured_radius: configured_rectangle_radius(
                compatibility,
                ctx.node_corner_radius_config_override,
            ),
            native_label_color: None,
        }
    }

    pub(crate) fn inline_style(&self) -> Option<&str> {
        self.native_fill
            .as_ref()
            .map(|fill| fill.inline_style.as_str())
    }

    pub(crate) fn theme_style(&self) -> &str {
        self.native_fill
            .as_ref()
            .map_or("", PreparedNativeNodeFill::declaration)
    }

    pub(crate) fn agentflow_border(&self) -> Option<&str> {
        self.agentflow_border.as_deref()
    }

    fn default_stroke<'a>(&'a self, compatibility: &'a FlowchartCompatibilityBinding) -> &'a str {
        self.agentflow_border()
            .unwrap_or(if self.collapsed_agentflow {
                &compatibility.collapsed_agentflow_stroke
            } else {
                &compatibility.node_border
            })
    }
}

#[derive(Clone, Copy)]
pub struct NodeSelectionInputs<'a> {
    compatibility: &'a FlowchartCompatibilityBinding,
    node_stroke_width_config_override: bool,
    node_corner_radius_config_override: bool,
    collapsed_agentflow: bool,
    agentflow_palette_border: bool,
    native: Option<&'a FlowchartNativeStyle>,
}
impl<'a> NodeSelectionInputs<'a> {
    pub fn new(
        compatibility: &'a FlowchartCompatibilityBinding,
        render_config: &FlowchartRenderConfig,
        native: Option<&'a FlowchartNativeStyle>,
    ) -> Self {
        Self {
            compatibility,
            node_stroke_width_config_override: render_config.node_stroke_width_config_override,
            node_corner_radius_config_override: render_config.node_corner_radius_config_override,
            collapsed_agentflow: false,
            agentflow_palette_border: false,
            native,
        }
    }

    pub fn for_collapsed_agentflow(mut self) -> Self {
        self.collapsed_agentflow = true;
        self
    }

    pub(crate) fn with_agentflow_palette_border(mut self, enabled: bool) -> Self {
        self.agentflow_palette_border = enabled;
        self
    }
}

impl PreparedNodeTerminal {
    #[allow(
        clippy::too_many_arguments,
        reason = "The prepared source typography joins existing independent node facet inputs"
    )]
    pub fn prepare(
        class_defs: &FlowchartClassDefinitions<'_>,
        node_classes: &mut FlowchartNodeClassStyles<'_>,
        (classes, inline_styles, include_default_class): (&[String], &[String], bool),
        terminal_shape: Option<&str>,
        structural: &FlowchartStructuralLabelTypography,
        (source_text_style, prepare_radii): (Option<Arc<FlowchartNodeSourceTypography>>, bool),
        ordinal: Option<usize>,
        inputs: &NodeSelectionInputs<'_>,
        work: &Arc<OperationWorkMeter>,
    ) -> Result<(Option<Self>, Option<[f64; 2]>)> {
        let authored_shape = terminal_shape.and_then(FlowchartShape::resolve);
        let shape = authored_shape.filter(|_| inputs.native.is_some());
        let terminal_sources = NodeSourcePaint::prepare_shape(
            shape.or(authored_shape.filter(|shape| *shape == FlowchartShape::Text)),
            class_defs,
            // Class selectors follow the CSS writer's mode, which can differ from node labels.
            inputs.compatibility.html_labels,
            inputs.compatibility.look.is_hand_drawn(),
            work,
        )?;
        if source_text_style.is_none() && !prepare_radii {
            return Ok((None, None));
        }
        let source = node_classes.compile_with_charge(
            classes,
            inline_styles,
            include_default_class,
            |units| work.charge(units),
        )?;
        let mut selection = PreparedNodeSelection::prepare(inputs, &source);
        if let Some(native) = inputs.native {
            selection.native_radius = native_rectangle_radius(
                shape,
                source.has_source_radius() || terminal_sources.radius,
                native.form.radius,
            );
        }
        let radii = selection.local_radii(authored_shape, inputs.compatibility);
        let Some(source_text_style) = source_text_style else {
            return Ok((None, radii));
        };
        if let Some(native) = inputs.native {
            if inputs.agentflow_palette_border
                && source.stroke.is_none()
                && !terminal_sources.stroke
                && !source.resets_paint
                && let Some(stroke) = native.agentflow_node_stroke(classes)
            {
                selection.agentflow_border = Some(node_paint_color(stroke)?);
            }
            if let Some((fill, text)) = native.node_colors(shape, ordinal, classes) {
                if source.fill.is_none() && !terminal_sources.fill && !source.resets_paint {
                    selection.native_fill =
                        Some(PreparedNativeNodeFill::new(&source.node_style, fill, work)?);
                }
                if !source.has_source_label_foreground() && structural.foreground.is_none() {
                    selection.native_label_color = Some(node_paint_color(text)?);
                }
            }
            if source.stroke_width.is_none() && !terminal_sources.stroke_width {
                selection.stroke_width = native.form.stroke_width as f32;
            }
        }
        // Only the no-label junction writer consumes this fallback.
        if matches!(
            terminal_shape,
            Some("f-circ" | "junction" | "filled-circle")
        ) && selection.native_fill.is_none()
            && source.node_style.trim().is_empty()
        {
            let border = selection.default_stroke(inputs.compatibility);
            selection.junction_style = Some(format!("fill: {border} !important;"));
        }
        let rough_group_style = if inputs.compatibility.look.is_hand_drawn() {
            prepare_hand_drawn_shape_group_style(inline_styles)
        } else {
            String::new()
        };
        Ok((
            Some(Self {
                source_text_style,
                source,
                has_structural_label_foreground: structural.foreground.is_some(),
                has_structural_fill: terminal_sources.fill,
                rough_group_style,
                selection,
            }),
            radii,
        ))
    }

    pub(crate) fn authored_fill_label_ink(&self, default_ink: &str) -> Option<&'static str> {
        if self.has_structural_label_foreground {
            return None;
        }
        authored_fill_label_ink(&self.source, default_ink)
    }

    // The terminal owns the compiled declarations and shares the operation's compatibility paint.
    pub fn fill_color<'a>(&'a self, compatibility: &'a FlowchartCompatibilityBinding) -> &'a str {
        self.selection
            .native_fill
            .as_ref()
            .map(PreparedNativeNodeFill::fill)
            .or(self.source.fill.as_deref())
            .unwrap_or(&compatibility.main_bkg)
    }

    pub fn stroke_color<'a>(&'a self, compatibility: &'a FlowchartCompatibilityBinding) -> &'a str {
        self.source
            .stroke
            .as_deref()
            .unwrap_or_else(|| self.selection.default_stroke(compatibility))
    }

    pub fn stroke_dasharray(&self) -> &str {
        self.source
            .stroke_dasharray
            .as_deref()
            .map_or("0 0", str::trim)
    }
}

pub(crate) fn authored_fill_label_ink(
    source: &FlowchartCompiledStyles,
    default_ink: &str,
) -> Option<&'static str> {
    if source.has_source_label_foreground() || source.known_fill_opacity != Some(1.0) {
        return None;
    }
    let backdrop = literal_fill(source.fill.as_deref()?)?;
    adaptive_text_ink(backdrop, literal_fill(default_ink)?)
}

pub(crate) fn label_over_node_fill(shape: Option<FlowchartShape>) -> bool {
    match shape {
        Some(FlowchartShape::Bpmn(shape)) => shape == BpmnShape::Activity,
        Some(
            FlowchartShape::Icon
            | FlowchartShape::IconCircle
            | FlowchartShape::IconRounded
            | FlowchartShape::IconSquare
            | FlowchartShape::ImageSquare
            | FlowchartShape::BraceLeft
            | FlowchartShape::BraceRight
            | FlowchartShape::Braces,
        )
        | None => false,
        Some(_) => true,
    }
}

fn prepare_hand_drawn_shape_group_style(inline_styles: &[String]) -> String {
    let mut node_decls: Vec<String> = Vec::new();
    let mut text_decls: Vec<String> = Vec::new();

    for raw in inline_styles {
        for decl in flowchart_split_mermaid_style_decls(raw) {
            let Some((key, value)) = mermaid_style::parse_safe_style_decl(decl) else {
                continue;
            };
            if mermaid_style::is_label_style_key(key) {
                text_decls.push(format!("{key}:{value}"));
            } else {
                node_decls.push(format!("{key}:{value} !important"));
            }
        }
    }

    if node_decls.is_empty() {
        text_decls.join(";")
    } else {
        node_decls.join(";")
    }
}

#[cfg(all(test, feature = "layout-shoal-flat"))]
mod shoal_rectangle_radius_tests {
    use super::*;
    use crate::style::flowchart_node_layout_style_with_observer;
    use indexmap::IndexMap;
    use merman_model::{MermaidConfig, OperationControl, resources::InputResourcePolicy};
    use merman_render_core::text::TextStyle;

    fn radii(
        shape: FlowchartShape,
        definitions: &IndexMap<String, Vec<String>>,
        assigned: &[String],
        inline: &[String],
    ) -> Option<(f64, f64)> {
        let config = PresentationConfig::from_config_controlled(
            MermaidConfig::from_value(serde_json::json!({"htmlLabels": false})),
            &InputResourcePolicy::default(),
            &OperationControl::new(),
        )
        .unwrap()
        .unwrap();
        let theme = FlowchartPreparedTheme::resolve(&config, None, None);
        let classes = FlowchartClassDefinitions::new(definitions);
        let mut sources = RectangleRadiusSources::default();
        flowchart_node_layout_style_with_observer(
            &TextStyle::default(),
            definitions,
            assigned,
            inline,
            |declaration| sources.observe(declaration),
        );
        let root = merman_render_core::config::ResolvedRootConfig::from_presentation(&config);
        prepare_shoal_rectangle_radii(shape, sources, &theme, &root, &classes, |_| Ok(())).unwrap()
    }

    #[test]
    fn shoal_rectangle_radii_follow_class_inline_and_important_priority() {
        let definitions = IndexMap::from([
            ("default".to_owned(), vec!["rx:9px".to_owned()]),
            (
                "corner".to_owned(),
                vec!["rx:11px!important,ry:4px".to_owned()],
            ),
        ]);
        let classes = ["corner".to_owned()];
        for (inline, expected) in [
            ("RX:19px,ry:2px", Some((11.0, 2.0))),
            ("RX:19px!important,ry:0", Some((0.0, 0.0))),
            ("RX:19px!important,ry:var(--radius)", None),
            ("RX:19px!important,all:initial", None),
        ] {
            assert_eq!(
                radii(
                    FlowchartShape::Process,
                    &definitions,
                    &classes,
                    &[inline.to_owned()],
                ),
                expected,
                "{inline}"
            );
        }
    }

    #[test]
    fn shoal_rectangle_radii_keep_fallback_and_unverified_shells_distinct() {
        let no_classes = IndexMap::new();
        let inline = ["ry:12px".to_owned()];
        assert_eq!(
            radii(FlowchartShape::Process, &no_classes, &[], &inline),
            Some((12.0, 12.0))
        );
        assert_eq!(
            radii(FlowchartShape::RoundedRectangle, &no_classes, &[], &inline),
            Some((5.0, 12.0))
        );
        assert_eq!(
            radii(FlowchartShape::RoundedRectangle, &no_classes, &[], &[]),
            None
        );
        let assigned = ["custom".to_owned()];
        for (class, source, expected) in [
            ("nodes", "rx:3px", None),
            ("nodes", "all:initial", None),
            ("node", "rx:0px", Some((0.0, 0.0))),
            ("default", "rx:9px", Some((9.0, 12.0))),
        ] {
            let structural = IndexMap::from([
                (class.to_owned(), vec![source.to_owned()]),
                ("custom".to_owned(), vec!["fill:#123456".to_owned()]),
            ]);
            assert_eq!(
                radii(FlowchartShape::Process, &structural, &assigned, &inline),
                expected,
                "{class}: {source}"
            );
            assert_eq!(
                radii(
                    FlowchartShape::Process,
                    &structural,
                    &assigned,
                    &["rx:7px,ry:12px".to_owned()]
                ),
                Some((7.0, 12.0))
            );
        }
    }
}

#[cfg(test)]
mod native_paint_style_tests {
    use super::*;
    use merman_render_core::{
        Error,
        resources::{RenderResourcePolicy, ResourceLimitId},
    };

    fn work() -> Arc<OperationWorkMeter> {
        Arc::new(OperationWorkMeter::new(RenderResourcePolicy::default()))
    }

    #[test]
    fn plain_native_fill_needs_no_style_separator() {
        let paint = PreparedNativeNodeFill::new("", Color::rgb(1, 42, 175), &work()).unwrap();
        assert_eq!(paint.inline_style, "fill:#012AAF");
        assert_eq!(paint.declaration(), "fill:#012AAF");
        assert_eq!(paint.fill(), "#012AAF");
    }

    #[test]
    fn native_paint_views_skip_the_authored_utf8_style_prefix() {
        let source = "stroke-width:2px !important;--custom:é🙂 !important";
        let paint =
            PreparedNativeNodeFill::new(source, Color::rgba(0, 16, 170, 64), &work()).unwrap();
        assert_eq!(
            paint.inline_style,
            "stroke-width:2px !important;--custom:é🙂 !important;fill:#0010AA40"
        );
        assert_eq!(paint.declaration(), "fill:#0010AA40");
        assert_eq!(paint.fill(), "#0010AA40");
    }

    #[test]
    fn native_fill_reserves_each_copy_of_shared_source_style() {
        let source = format!("--custom:{} !important", "a".repeat(16_384));
        let budget = source.len() + ";fill:#RRGGBBAA".len();
        let policy = RenderResourcePolicy::default()
            .with_limit(ResourceLimitId::MaxPreparedTextRetainedBytes, budget)
            .unwrap();
        let work = Arc::new(OperationWorkMeter::new(policy));
        let fill = Color::rgba(0, 16, 170, 64);
        let first = PreparedNativeNodeFill::new(&source, fill, &work).unwrap();
        assert_eq!(work.prepared_text_retained_bytes(), budget);
        assert!(matches!(
            PreparedNativeNodeFill::new(&source, fill, &work),
            Err(Error::ResourceLimitExceeded(error)) if error.limit == "max_prepared_text_retained_bytes"
        ));
        drop(first);
        assert_eq!(work.prepared_text_retained_bytes(), 0);
    }

    #[test]
    fn native_node_style_reports_capacity_overflow() {
        assert!(matches!(
            node_paint_buffer(usize::MAX),
            Err(merman_render_core::Error::LayoutAllocationFailed {
                backend: "flowchart"
            })
        ));
    }
}

#[cfg(test)]
mod rough_group_style_tests {
    use super::prepare_hand_drawn_shape_group_style;

    #[test]
    fn shape_declarations_keep_source_order_and_original_priority_suffix() {
        let source = [
            "font-size:19px,fill:#112233,stroke:#445566 !important".to_owned(),
            "fill:#aabbcc".to_owned(),
        ];
        assert_eq!(
            prepare_hand_drawn_shape_group_style(&source),
            "fill:#112233 !important;stroke:#445566 !important !important;fill:#aabbcc !important"
        );
    }

    #[test]
    fn text_fallback_preserves_priority_and_rejects_unsafe_source_values() {
        let source = [
            "color:#112233 !important,font-size:19px".to_owned(),
            "fill:red;</style><svg>".to_owned(),
            "background:url(javascript:alert(1))".to_owned(),
        ];
        assert_eq!(
            prepare_hand_drawn_shape_group_style(&source),
            "color:#112233 !important;font-size:19px"
        );
    }
}
