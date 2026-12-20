//! Literal paint declarations shared by both Compact Flowchart producers.

use merman_model::{
    OperationPhase, css_color,
    families::flowchart::{
        render_graph::RenderEdge as FlowEdge, render_graph::RenderGraph as FlowchartModel,
    },
};
use merman_render_core::{
    Error, Result,
    paint_scene::{SceneColor, SceneStroke},
    resources::{MAX_SVG_BACKEND_COORDINATE_MAGNITUDE, OperationWorkMeter},
    svg_output::SvgOutputProfile,
};
use rustc_hash::FxHashMap;

use crate::shapes::FlowchartShape;

const MAX_DECLARATION_BYTES: usize = 8 * 1024;
const TRANSPARENT: SceneColor = SceneColor {
    red: 0.0,
    green: 0.0,
    blue: 0.0,
    alpha: 0.0,
};

pub(crate) fn color_key(color: SceneColor) -> [u64; 4] {
    [color.red, color.green, color.blue, color.alpha].map(f64::to_bits)
}

#[derive(Clone, Copy)]
struct Cascaded<T>(Option<(T, bool)>);

impl<T> Default for Cascaded<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: Copy> Cascaded<T> {
    fn value(self) -> Option<T> {
        self.0.map(|(value, _)| value)
    }

    fn overlay(&mut self, newer: Self) {
        if let Some((_, important)) = newer.0
            && (important || !self.0.is_some_and(|(_, previous)| previous))
        {
            *self = newer;
        }
    }

    fn set(&mut self, value: T, important: bool) {
        self.overlay(Self(Some((value, important))));
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct CompactStyle {
    fill: Cascaded<Option<SceneColor>>,
    stroke: Cascaded<SceneColor>,
    width: Cascaded<f64>,
    dash: Cascaded<Option<[f64; 2]>>,
    text: Cascaded<SceneColor>,
    rx: Cascaded<f64>,
    ry: Cascaded<f64>,
}

impl CompactStyle {
    fn overlay(&mut self, newer: Self) {
        self.fill.overlay(newer.fill);
        self.stroke.overlay(newer.stroke);
        self.width.overlay(newer.width);
        self.dash.overlay(newer.dash);
        self.text.overlay(newer.text);
        self.rx.overlay(newer.rx);
        self.ry.overlay(newer.ry);
    }

    pub(crate) fn fill(self) -> Option<Option<SceneColor>> {
        self.fill.value()
    }

    #[cfg(all(
        feature = "native-compact",
        any(feature = "diagram-agentflow", feature = "diagram-flowchart"),
        any(
            feature = "layout-dagre",
            feature = "layout-elk",
            feature = "layout-shoal-flat"
        )
    ))]
    pub(crate) fn stroke_color(self) -> Option<SceneColor> {
        self.stroke.value()
    }

    pub(crate) fn stroke_width(self) -> Option<f64> {
        self.width.value()
    }

    pub(crate) fn has_stroke(self) -> bool {
        self.stroke.0.is_some() || self.width.0.is_some() || self.dash.0.is_some()
    }

    pub(crate) fn stroke(self, mut base: SceneStroke) -> SceneStroke {
        base.color = self.stroke.value().unwrap_or(base.color);
        base.width = self.width.value().unwrap_or(base.width);
        base.dash = self.dash.value().unwrap_or(base.dash);
        base
    }

    pub(crate) fn text_color(self) -> Option<SceneColor> {
        self.text.value()
    }

    pub(crate) fn has_body_paint(self) -> bool {
        self.fill.0.is_some() || self.has_stroke()
    }

    #[cfg(all(feature = "lean-flowchart", feature = "layout-shoal-flat"))]
    pub(crate) fn rectangle_radii(self, shape: FlowchartShape) -> Option<[f64; 2]> {
        let (rx, ry) = (self.rx.value(), self.ry.value());
        if rx.is_none() && ry.is_none() {
            return None;
        }
        let fallback = (shape == FlowchartShape::RoundedRectangle).then_some(5.0);
        let rx = rx.or(fallback).or(ry).unwrap_or_default();
        Some([rx, ry.or(fallback).unwrap_or(rx)])
    }
}

pub(crate) struct CompactStyles<'a> {
    classes: FxHashMap<&'a str, CompactStyle>,
    edge_defaults: CompactStyle,
    work: &'a OperationWorkMeter,
    phase: OperationPhase,
}

impl<'a> CompactStyles<'a> {
    pub(crate) fn new(
        model: &'a FlowchartModel,
        work: &'a OperationWorkMeter,
        phase: OperationPhase,
    ) -> Result<Self> {
        let mut styles = Self {
            classes: FxHashMap::default(),
            edge_defaults: CompactStyle::default(),
            work,
            phase,
        };
        work.charge_work(model.class_defs.len(), phase)?;
        styles
            .classes
            .try_reserve(model.class_defs.len())
            .map_err(|_| Error::LayoutAllocationFailed {
                backend: "Flowchart compact classes",
            })?;
        for (name, declarations) in &model.class_defs {
            // These selectors reach structural SVG groups in the parity renderer.
            if matches!(
                name.as_str(),
                "root"
                    | "nodes"
                    | "clusters"
                    | "cluster"
                    | "flow-cluster"
                    | "edgePaths"
                    | "edgeLabels"
                    | "edgeLabel"
                    | "label"
                    | "labelBkg"
                    | "flowchart-link"
                    | "marker"
                    | "cross"
                    | "openArrow"
                    | "hollowCircle"
                    | "flowchart"
                    | "agentflow"
                    | "swimlane"
            ) {
                return Err(styles.unsupported("flowchart-structural-class")?);
            }
            let mut style = CompactStyle::default();
            styles.apply(&mut style, declarations, false)?;
            styles.classes.insert(name, style);
        }
        if let Some(defaults) = &model.edge_defaults {
            let mut style = CompactStyle::default();
            styles.apply(&mut style, &defaults.style, true)?;
            styles.edge_defaults = style;
        }
        Ok(styles)
    }

    pub(crate) fn node(
        &self,
        shape: FlowchartShape,
        classes: &[String],
        inline: &[String],
    ) -> Result<CompactStyle> {
        let mut style = CompactStyle::default();
        if !self.classes.is_empty() {
            let implicit = ["default", "node"]
                .into_iter()
                .filter(|name| *name != "default" || shape != FlowchartShape::CollapsedGroup);
            for name in implicit.chain(classes.iter().map(String::as_str)) {
                self.work
                    .charge_work(1 + name.len().div_ceil(32), self.phase)?;
                if let Some(class) = self.classes.get(name) {
                    style.overlay(*class);
                }
            }
        }
        self.apply(&mut style, inline, false)?;
        if (style.rx.0.is_some() || style.ry.0.is_some())
            && !matches!(
                shape,
                FlowchartShape::Process | FlowchartShape::RoundedRectangle
            )
            || style.has_body_paint()
                && matches!(shape, FlowchartShape::Text | FlowchartShape::CollapsedGroup)
        {
            return Err(self.unsupported("flowchart-node-style")?);
        }
        Ok(style)
    }

    pub(crate) fn edge(&self, edge: &FlowEdge) -> Result<CompactStyle> {
        let mut style = self.edge_defaults;
        self.apply(&mut style, &edge.style, true)?;
        Ok(style)
    }

    fn apply(&self, style: &mut CompactStyle, declarations: &[String], edge: bool) -> Result<()> {
        let reason = if edge {
            "flowchart-edge-style"
        } else {
            "flowchart-node-style"
        };
        for raw in declarations {
            self.work
                .charge_work(1 + raw.len().div_ceil(32), self.phase)?;
            if raw.len() > MAX_DECLARATION_BYTES || !apply_declaration(style, raw, edge) {
                return Err(self.unsupported(reason)?);
            }
        }
        Ok(())
    }

    fn unsupported(&self, reason: &'static str) -> Result<Error> {
        self.work.checkpoint(self.phase)?;
        Ok(Error::UnsupportedSvgOutputProfile {
            profile: SvgOutputProfile::NativeCompact,
            reason,
        })
    }
}

fn apply_declaration(style: &mut CompactStyle, raw: &str, edge: bool) -> bool {
    fn parse(style: &mut CompactStyle, raw: &str, edge: bool) -> Option<()> {
        // The Flowchart parser already splits Mermaid comma-separated declarations and unescapes
        // commas inside values. Keep the typed subset independent of the parity CSS parser.
        let (property, value) = raw.split_once(':')?;
        let (value, important) = match value.rsplit_once('!') {
            Some((value, suffix)) if suffix.trim().eq_ignore_ascii_case("important") => {
                (value, true)
            }
            Some(_) => return None,
            None => (value, false),
        };
        let value = value.trim();
        let none = value.eq_ignore_ascii_case("none");
        let property = property.trim();
        let property = if property.bytes().any(|byte| byte.is_ascii_uppercase()) {
            std::borrow::Cow::Owned(property.to_ascii_lowercase())
        } else {
            std::borrow::Cow::Borrowed(property)
        };
        match property.as_ref() {
            // FlowDB adds this declaration to indexed linkStyle statements. Edge paths are
            // already unfilled in PaintScene.
            "fill" if edge && none => {}
            "fill" if !edge => style
                .fill
                .set(if none { None } else { Some(color(value)?) }, important),
            "stroke" => style
                .stroke
                .set(if none { TRANSPARENT } else { color(value)? }, important),
            "stroke-width" => style.width.set(length(value)?, important),
            "stroke-dasharray" => style
                .dash
                .set(if none { None } else { dash(value)? }, important),
            "color" => style.text.set(color(value)?, important),
            "rx" if !edge => style.rx.set(length(value)?, important),
            "ry" if !edge => style.ry.set(length(value)?, important),
            _ => return None,
        }
        Some(())
    }
    parse(style, raw, edge).is_some()
}

fn color(value: &str) -> Option<SceneColor> {
    let color = css_color::parse(value)?.rgba;
    [color.red, color.green, color.blue, color.alpha]
        .into_iter()
        .all(f64::is_finite)
        .then_some(color)
}

fn length(value: &str) -> Option<f64> {
    let split = value.len().saturating_sub(2);
    let number = if value
        .get(split..)
        .is_some_and(|unit| unit.eq_ignore_ascii_case("px"))
    {
        &value[..split]
    } else {
        value
    };
    let number = number.parse().ok()?;
    (0.0..=MAX_SVG_BACKEND_COORDINATE_MAGNITUDE as f64)
        .contains(&number)
        .then_some(number)
}

fn dash(value: &str) -> Option<Option<[f64; 2]>> {
    let [on, off] = if let Some((on, off)) = value.split_once(',') {
        [length(on.trim())?, length(off.trim())?]
    } else {
        let mut parts = value.split_ascii_whitespace();
        let on = length(parts.next()?)?;
        let off = parts.next().map_or(Some(on), length)?;
        if parts.next().is_some() {
            return None;
        }
        [on, off]
    };
    Some((on > 0.0 || off > 0.0).then_some([on, off]))
}
