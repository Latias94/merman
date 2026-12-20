use merman_model::{
    families::flowchart::render_graph::RenderGraph as FlowchartModel,
    presentation::PresentationConfig,
};
use merman_render_core::theme_svg::edge_label_background::TransparentCanvasCaption;
use merman_render_core::{mermaid_style::font_family_css, text::TextStyle};
use merman_theme_contract::v2::{
    Color, DataPalette, EdgeLabelBackground, EdgeStyle, Elevation, FamilyTheme, Form,
};

use crate::shapes::FlowchartShape;

#[derive(Debug)]
pub struct FlowchartNativeStyle {
    pub form: Form,
    pub elevation: Elevation,
    pub canvas: Color,
    pub(crate) caption_theme_surface: Color,
    pub node: Color,
    pub border: Color,
    pub container: Color,
    pub emphasis: Color,
    pub(crate) on_emphasis: Color,
    pub(crate) guide: Color,
    pub title_style: TextStyle,
    pub(super) callout: Color,
    on_callout: Color,
    data: DataPalette,
    node_ordinal_palette: bool,
}

impl FlowchartNativeStyle {
    pub(super) fn resolve(theme: &FamilyTheme, background: Option<Color>) -> Self {
        let roles = &theme.roles;
        let typography = &theme.typography;
        Self {
            form: theme.form,
            elevation: theme.elevation.clone(),
            canvas: background.unwrap_or_else(|| roles.canvas.first_color()),
            caption_theme_surface: TransparentCanvasCaption::theme_surface(theme),
            node: roles.surface_node,
            border: roles.stroke_border,
            container: roles.surface_container,
            emphasis: roles.surface_emphasis,
            on_emphasis: roles.text_on_emphasis,
            guide: roles.stroke_guide,
            title_style: TextStyle {
                font_family: Some(font_family_css(typography.stack(typography.title_family))),
                font_size: typography.base_size_px * 1.25,
                font_weight: Some(typography.title_weight.to_string()),
                font_style: None,
            },
            callout: roles.surface_callout,
            on_callout: roles.text_callout,
            data: theme.data.clone(),
            node_ordinal_palette: theme.node_ordinal_palette,
        }
    }

    pub(crate) fn uses_node_ordinal_palette(&self) -> bool {
        self.node_ordinal_palette
    }

    pub(crate) fn edge_label_backing_mode(&self) -> EdgeLabelBackground {
        match self.form.edge_label_bg {
            EdgeLabelBackground::Canvas if self.canvas.channels()[3] == 0 => {
                EdgeLabelBackground::Transparent
            }
            EdgeLabelBackground::Pill
                if self.node.channels()[3] == 0 && self.border.channels()[3] == 0 =>
            {
                EdgeLabelBackground::Transparent
            }
            mode => mode,
        }
    }

    pub fn node_colors(
        &self,
        shape: Option<FlowchartShape>,
        ordinal: Option<usize>,
        classes: &[String],
    ) -> Option<(Color, Color)> {
        let kind = agentflow_node_kind(classes);
        if let Some(slot) = agentflow_data_slot(kind) {
            return Some((self.data.fill(slot), self.data.fill_ink(slot)));
        }
        match kind {
            Some("decision") => return Some((self.emphasis, self.on_emphasis)),
            Some("refdoc") => return Some((self.callout, self.on_callout)),
            _ => {}
        }
        match shape {
            Some(
                FlowchartShape::Stadium
                | FlowchartShape::Circle
                | FlowchartShape::DoubleCircle
                | FlowchartShape::Diamond
                | FlowchartShape::Choice
                | FlowchartShape::FramedCircle,
            ) => Some((self.emphasis, self.on_emphasis)),
            Some(FlowchartShape::Note) => Some((self.callout, self.on_callout)),
            Some(FlowchartShape::Anchor | FlowchartShape::Text | FlowchartShape::FilledCircle)
            | None => None,
            _ => ordinal
                .filter(|_| self.node_ordinal_palette)
                .map(|ordinal| {
                    let index = ordinal.saturating_sub(1);
                    (self.data.fill(index), self.data.fill_ink(index))
                }),
        }
    }

    pub(crate) fn agentflow_node_stroke(&self, classes: &[String]) -> Option<Color> {
        agentflow_data_slot(agentflow_node_kind(classes)).map(|slot| self.data.ink(slot))
    }

    pub(crate) fn agentflow_node_strokes(&self) -> impl Iterator<Item = Color> + '_ {
        (0..AGENTFLOW_PALETTE_KINDS.len()).map(|slot| self.data.ink(slot))
    }

    pub fn has_depth(&self) -> bool {
        !matches!(self.elevation, Elevation::Flat)
    }
}

fn agentflow_node_kind(classes: &[String]) -> Option<&str> {
    classes
        .iter()
        .find_map(|class| class.strip_prefix("af-kind-"))
}

const AGENTFLOW_PALETTE_KINDS: [&str; 5] = ["tool", "task", "input", "action", "connector"];

fn agentflow_data_slot(kind: Option<&str>) -> Option<usize> {
    let kind = kind?;
    AGENTFLOW_PALETTE_KINDS
        .iter()
        .position(|&name| name == kind)
}

pub fn default_curve(
    edge_style: EdgeStyle,
    model: &FlowchartModel,
    config: &PresentationConfig,
) -> Option<&'static str> {
    default_curve_with_explicit(
        edge_style,
        model,
        merman_render_core::config::flowchart_curve_is_explicit(config),
    )
}

pub(crate) fn default_curve_with_root(
    edge_style: EdgeStyle,
    model: &FlowchartModel,
    root: &merman_render_core::config::ResolvedRootConfig,
) -> Option<&'static str> {
    default_curve_with_explicit(edge_style, model, root.explicit().flowchart_curve())
}

fn default_curve_with_explicit(
    edge_style: EdgeStyle,
    model: &FlowchartModel,
    curve_explicit: bool,
) -> Option<&'static str> {
    if curve_explicit
        || model
            .edge_defaults
            .as_ref()
            .is_some_and(|defaults| defaults.interpolate.is_some())
    {
        return None;
    }
    Some(match edge_style {
        EdgeStyle::Curved => "basis",
        EdgeStyle::Orthogonal => "step",
        EdgeStyle::Straight | EdgeStyle::Sketch => "linear",
    })
}
