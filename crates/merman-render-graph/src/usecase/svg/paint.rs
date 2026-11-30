use super::super::{UsecaseEdgePlan, theme::UsecaseCssPaint};
use super::{Color, FamilyTheme, Paint, Rect, Result, UsecasePaintedEdge};
use merman_model::presentation::PresentationConfig;
use merman_render_core::{
    mermaid_style::{CssCascadedValue, CssDeclarationWinner, visit_parsed_style_declarations},
    resources::OperationWorkMeter,
    theme_svg::{
        contrast::{self, Backdrop as ContrastBackdrop, GRAPHIC_CONTRAST},
        edge_label_background::{adaptive_text_ink, literal_fill, literal_opacity},
    },
};

#[derive(Clone, Copy)]
pub(super) struct ShapeFill {
    color: Color,
    opacity: f64,
    authored: bool,
}

impl ShapeFill {
    pub(super) fn resolve(
        style: &str,
        base: &UsecaseCssPaint,
        palette_fill: Option<&str>,
        config: &PresentationConfig,
    ) -> Option<Self> {
        const PROPERTIES: [&str; 10] = [
            "fill",
            "opacity",
            "fill-opacity",
            "display",
            "visibility",
            "filter",
            "mask",
            "clip-path",
            "transform",
            "mix-blend-mode",
        ];
        let mut winners = [None; PROPERTIES.len()];
        let mut has_geometry = false;
        visit_parsed_style_declarations(style, |declaration| {
            for (property, winner) in PROPERTIES.into_iter().zip(&mut winners) {
                CssDeclarationWinner::observe(winner, property, &declaration);
            }
            has_geometry |= matches!(
                declaration.property(),
                "x" | "y" | "width" | "height" | "rx" | "ry" | "cx" | "cy" | "d"
            );
        });
        let [
            fill,
            opacity,
            fill_opacity,
            display,
            visibility,
            filter,
            mask,
            clip,
            transform,
            blend,
        ] = winners;
        let display = paint_value(display, "inline", false)?;
        let visibility = paint_value(visibility, "visible", true)?;
        if display.eq_ignore_ascii_case("none")
            || visibility.eq_ignore_ascii_case("hidden")
            || visibility.eq_ignore_ascii_case("collapse")
        {
            return Some(Self {
                color: Color::TRANSPARENT,
                opacity: 0.0,
                authored: false,
            });
        }
        for winner in [filter, mask, clip, transform] {
            if !paint_value(winner, "none", false)?.eq_ignore_ascii_case("none") {
                return None;
            }
        }
        if has_geometry || !paint_value(blend, "normal", false)?.eq_ignore_ascii_case("normal") {
            return None;
        }
        let (fill, authored) = if fill.is_some() {
            (paint_value(fill, "black", true)?, true)
        } else if let Some(fill) = palette_fill {
            (
                fill,
                config.explicit_config_owns_path("themeVariables.bkgColorArray"),
            )
        } else {
            (base.css(), base.is_authored(config))
        };
        Some(Self {
            color: literal_fill(fill)?,
            opacity: literal_opacity(paint_value(opacity, "1", false)?)?
                * literal_opacity(paint_value(fill_opacity, "1", true)?)?,
            authored,
        })
    }

    fn is_clear(self) -> bool {
        self.opacity == 0.0 || self.color.channels()[3] == 0
    }

    fn opaque_color(self) -> Option<Color> {
        (self.opacity == 1.0 && self.color.channels()[3] == u8::MAX).then_some(self.color)
    }

    pub(super) fn over(self, backdrop: Color) -> Color {
        self.color.composite(backdrop, self.opacity)
    }
}

/// Paint inherited from an SVG ancestor and context-dependent values have no local sample.
fn paint_value<'a>(
    winner: Option<CssDeclarationWinner<'a>>,
    initial: &'a str,
    inherits: bool,
) -> Option<&'a str> {
    match winner.map(|winner| winner.value(inherits)) {
        Some(CssCascadedValue::Specified(value)) => Some(value),
        Some(CssCascadedValue::Inherited | CssCascadedValue::Unresolved) => None,
        None | Some(CssCascadedValue::Initial) => Some(initial),
    }
}

pub(super) fn unowned_ink(paint: &UsecaseCssPaint, config: &PresentationConfig) -> Option<Color> {
    if paint.is_authored(config) {
        return None;
    }
    literal_fill(paint.css())
}

pub(super) fn label_ink(
    fill: Option<ShapeFill>,
    default_ink: Option<Color>,
    sample_backdrop: impl FnOnce(ShapeFill) -> Result<Option<Color>>,
) -> Result<Option<&'static str>> {
    let Some((fill, ink)) = fill
        .filter(|fill| fill.authored && !fill.is_clear())
        .zip(default_ink)
    else {
        return Ok(None);
    };
    let backdrop = match fill.opaque_color() {
        Some(color) => Some(color),
        None => sample_backdrop(fill)?,
    };
    Ok(backdrop.and_then(|backdrop| adaptive_text_ink(backdrop, ink)))
}

pub(super) struct PanelSurfaces<'a> {
    canvas: Color,
    panels: Vec<(Rect, Option<ShapeFill>)>,
    has_authored_fill: bool,
    work: &'a OperationWorkMeter,
}

impl<'a> PanelSurfaces<'a> {
    pub(super) fn new(
        theme: Option<&FamilyTheme>,
        canvas_override: Option<Color>,
        work: &'a OperationWorkMeter,
    ) -> Self {
        let canvas = canvas_override
            .or_else(|| match &theme?.roles.canvas {
                Paint::Solid(color) => Some(*color),
                Paint::LinearGradient(_) => None,
            })
            .unwrap_or(Color::TRANSPARENT);
        Self {
            canvas,
            panels: Vec::new(),
            has_authored_fill: false,
            work,
        }
    }

    pub(super) fn push(&mut self, body: Rect, tab: Option<Rect>, fill: Option<ShapeFill>) {
        if fill.is_some_and(ShapeFill::is_clear) {
            return;
        }
        self.has_authored_fill |= fill.is_some_and(|fill| fill.authored);
        self.panels.push((body, fill));
        // A translucent package tab is painted over its body and changes the local backdrop.
        if let Some(tab) = tab
            && fill.is_some_and(|fill| fill.opaque_color().is_none())
        {
            self.panels.push((tab, fill));
        }
    }

    pub(super) fn backdrop(&self, bounds: Rect) -> Result<Option<Color>> {
        Ok(self.uniform_surface(bounds)?.map(|surface| surface.color))
    }

    fn uniform_surface(&self, bounds: Rect) -> Result<Option<Backdrop>> {
        let mut over = Color::TRANSPARENT;
        let mut panel = false;
        let mut authored = false;
        // A partially covered envelope needs a sampler that can return multiple surfaces.
        for &(frame, fill) in self.panels.iter().rev() {
            self.work.charge_emit_work(1)?;
            if frame.intersect(bounds).area() == 0.0 {
                continue;
            }
            let Some(fill) = fill.filter(|_| frame.union(bounds) == frame) else {
                return Ok(None);
            };
            panel = true;
            authored |= fill.authored;
            over = over.composite(fill.over(Color::TRANSPARENT), 1.0);
            if fill.opaque_color().is_some() {
                return Ok(Some(Backdrop {
                    color: over,
                    panel,
                    authored,
                }));
            }
        }
        Ok((self.canvas.channels()[3] == u8::MAX).then(|| Backdrop {
            color: over.composite(self.canvas, 1.0),
            panel,
            authored,
        }))
    }

    pub(super) fn edge_paint<'paint>(
        &self,
        edge: &UsecasePaintedEdge,
        plan: &'paint UsecaseEdgePlan,
        role: &'paint UsecaseCssPaint,
        common_stroke: &UsecaseCssPaint,
        config: &PresentationConfig,
    ) -> Result<EdgePaint<'paint>> {
        let mut winners = [None; 4];
        self.work
            .charge_emit_work(plan.source_style.len().div_ceil(16))?;
        visit_parsed_style_declarations(&plan.source_style, |declaration| {
            for (property, winner) in ["stroke", "stroke-dasharray", "stroke-opacity", "opacity"]
                .into_iter()
                .zip(&mut winners)
            {
                CssDeclarationWinner::observe(winner, property, &declaration);
            }
        });
        let [stroke, dash, stroke_opacity, opacity] = winners;
        let full_opacity =
            [(stroke_opacity, true), (opacity, false)]
                .into_iter()
                .all(|(winner, inherits)| {
                    paint_value(winner, "1", inherits).and_then(literal_opacity) == Some(1.0)
                });
        let preferred =
            (stroke.is_none() && full_opacity && !role.is_authored(config)).then(|| role.css());
        let marker_stroke = if stroke.is_some() {
            paint_value(stroke, "none", true).filter(|value| literal_fill(value).is_some())
        } else {
            (role.css() != common_stroke.css()).then(|| role.css())
        };
        let mut paint = EdgePaint {
            stroke: None,
            markers: [MarkerPaint {
                stroke: marker_stroke,
                extension_fill: None,
                solid_stem_width: (plan.dotted
                    && !plan.animated
                    && dash.is_none()
                    && edge.stroke_radius > 0.0)
                    .then_some(2.0 * edge.stroke_radius),
            }; 2],
        };

        let sample_stroke = self.has_authored_fill && preferred.is_some();
        if !sample_stroke && self.panels.is_empty() {
            return Ok(paint);
        }
        let surface = if sample_stroke {
            self.uniform_surface(edge.paint_bounds)?
        } else {
            None
        };
        paint.stroke = surface.and_then(|surface| surface.stroke_ink(preferred));
        for ((marker, contact), style) in edge
            .markers
            .iter()
            .zip([edge.points.first(), edge.points.last()])
            .zip(&mut paint.markers)
        {
            let Some((marker, contact)) = marker.as_ref().zip(contact) else {
                continue;
            };
            let surface = if let Some(surface) = surface {
                Some(surface)
            } else if sample_stroke || marker.is_extension() {
                let radius = marker.contact_radius();
                let bounds =
                    Rect::from_center_size((contact.x, contact.y), (2.0 * radius, 2.0 * radius));
                self.uniform_surface(bounds)?
            } else {
                None
            };
            if let Some(surface) = surface {
                style.stroke = surface.stroke_ink(preferred).or(style.stroke);
                if marker.is_extension() && surface.panel && self.canvas.channels()[3] == u8::MAX {
                    style.extension_fill = Some(surface.color);
                }
            }
        }
        Ok(paint)
    }
}

#[derive(Clone, Copy)]
struct Backdrop {
    color: Color,
    panel: bool,
    authored: bool,
}

impl Backdrop {
    fn stroke_ink(self, preferred: Option<&str>) -> Option<&str> {
        let preferred = preferred?;
        let surface = ContrastBackdrop::new(self.color, self.authored);
        let (ink, _) = contrast::resolve(preferred, &[surface], GRAPHIC_CONTRAST)?;
        (ink != preferred).then_some(ink)
    }
}

pub(super) struct EdgePaint<'a> {
    pub(super) stroke: Option<&'a str>,
    pub(super) markers: [MarkerPaint<'a>; 2],
}

#[derive(Clone, Copy)]
pub(super) struct MarkerPaint<'a> {
    pub(super) stroke: Option<&'a str>,
    pub(super) extension_fill: Option<Color>,
    pub(super) solid_stem_width: Option<f64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usecase::{measure, theme::UsecaseCssBinding};
    use merman_model::families::usecase::UsecaseDiagramModel;
    use merman_render_core::{
        layout_work::OperationLayoutWorkControl, resources::RenderResourcePolicy,
        text::DeterministicTextMeasurer,
    };
    use std::sync::Arc;

    #[test]
    fn usecase_samples_the_same_ordered_shape_style_that_svg_emits() {
        let config = PresentationConfig::default();
        let mut paints = UsecaseCssBinding::new(config.as_value());
        paints.source_css_cascade = true;
        let mut model: UsecaseDiagramModel = serde_json::from_value(serde_json::json!({
            "direction": "LR", "nodes": [], "boundaries": [], "relationships": [],
            "notes": [], "json_nodes": [], "class_defs": []
        }))
        .unwrap();
        let cases = [
            (
                ["fill:white", "opacity:.2", "all:initial"],
                Some((Color::rgb(0, 0, 0), 1.0)),
            ),
            (
                ["fill:white", "all:initial", "fill:blue"],
                Some((Color::rgb(0, 0, 255), 1.0)),
            ),
            (
                ["fill:blue !important", "all:initial", "fill:red"],
                Some((Color::rgb(0, 0, 255), 1.0)),
            ),
            (
                ["fill:blue !important", "all:initial !important", "fill:red"],
                Some((Color::rgb(0, 0, 0), 1.0)),
            ),
            (["fill:white", "opacity:.2", "all:unset"], None),
            (["fill:white", "all:initial", "fill:var(--paint)"], None),
        ];
        for (i, (styles, _)) in cases.iter().enumerate() {
            model.nodes.push(
                serde_json::from_value(serde_json::json!({
                    "id": format!("A{i}"), "label": "A", "labelType": "text",
                    "kind": "useCaseEllipse", "actorType": "normal", "business": false,
                    "classes": [], "styles": styles,
                }))
                .unwrap(),
            );
        }
        let mut work = OperationLayoutWorkControl::new(Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input(),
        )));
        let (nodes, _) = measure::measure(
            &model,
            &config,
            &paints,
            &DeterministicTextMeasurer::default(),
            None,
            &mut work,
            #[cfg(feature = "layout-grid")]
            None,
        )
        .unwrap();
        for (node, (_, expected)) in nodes.iter().zip(cases) {
            let style = &node.source_style;
            let fill = ShapeFill::resolve(style, &paints.body, None, &config);
            assert_eq!(
                fill.map(|fill| (fill.color, fill.opacity)),
                expected,
                "{style}"
            );
            assert!(!style.contains("all:"), "{style}");
        }
    }
}
