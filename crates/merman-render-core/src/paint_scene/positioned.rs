//! Shared borrowing and placement helpers for family-owned native primitives.

use std::{borrow::Cow, collections::BTreeMap};

pub use kurbo::{Affine, Point, Rect};

use super::*;
use crate::{
    root_svg::{DiagramBounds, RootViewportContext, RootViewportSpec},
    text::{
        TextMeasurer, TextStyle, parse_css_font_stack, resolve_css_font_weight,
        svg_title_bbox_vertical_extents_px,
    },
};

pub fn unsupported(reason: &'static str) -> Error {
    Error::UnsupportedSvgOutputProfile {
        profile: crate::svg_output::SvgOutputProfile::NativeCompact,
        reason,
    }
}

pub fn fill(value: &str) -> Result<Option<SceneColor>> {
    if value.trim().eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    merman_model::css_color::parse(value.trim())
        .map(|color| Some(color.rgba))
        .ok_or_else(|| unsupported("unresolved family paint"))
}

pub fn ink(value: &str) -> Result<SceneColor> {
    Ok(fill(value)?.unwrap_or(SceneColor {
        red: 0.0,
        green: 0.0,
        blue: 0.0,
        alpha: 0.0,
    }))
}

pub fn paint(fill_value: &str, stroke_value: &str, width: f64) -> Result<ScenePaint> {
    if !width.is_finite() || width < 0.0 {
        return Err(unsupported("invalid family stroke width"));
    }
    Ok(ScenePaint {
        fill: fill(fill_value)?,
        stroke: fill(stroke_value)?.map(|color| SceneStroke::new(color, width)),
    })
}

pub fn scene_box(rect: Rect) -> SceneBox {
    SceneBox {
        x: rect.x0,
        y: rect.y0,
        width: rect.width(),
        height: rect.height(),
    }
}

pub fn rect(x: f64, y: f64, width: f64, height: f64) -> Result<Rect> {
    let rect = Rect::new(x, y, x + width, y + height);
    if !rect.is_finite() || width < 0.0 || height < 0.0 {
        return Err(unsupported("non-finite or negative family geometry"));
    }
    Ok(rect)
}

pub fn viewport(
    bounds: Rect,
    context: &RootViewportContext<'_>,
    canvas: Option<SceneColor>,
) -> Result<SceneViewport> {
    let bounds = DiagramBounds::from_extents(bounds.x0, bounds.y0, bounds.x1, bounds.y1, 0.0);
    let view_box = context
        .plan(RootViewportSpec::responsive(bounds))?
        .view_box()
        .ok_or_else(|| unsupported("family scene requires a viewBox"))?;
    Ok(SceneViewport {
        view_box: SceneBox {
            x: view_box.min_x,
            y: view_box.min_y,
            width: view_box.width,
            height: view_box.height,
        },
        width: view_box.width,
        height: view_box.height,
        canvas,
    })
}

/// Font properties shared between measurement and the positioned scene.
#[derive(Clone, Copy)]
pub struct LabelStyle<'a> {
    pub family: &'a str,
    pub size: f64,
    pub weight: Option<u16>,
    pub fill: SceneColor,
}

impl<'a> LabelStyle<'a> {
    pub fn from_text_style(style: &'a TextStyle, fill: SceneColor) -> Result<Self> {
        let weight = style
            .font_weight
            .as_deref()
            .map(|weight| {
                resolve_css_font_weight(weight, 400)
                    .ok_or_else(|| unsupported("unresolved family font weight"))
            })
            .transpose()?;
        Ok(Self {
            family: style.font_family.as_deref().unwrap_or("sans-serif"),
            size: style.font_size,
            weight,
            fill,
        })
    }

    pub fn measurement_style(self) -> TextStyle {
        TextStyle {
            font_family: Some(self.family.to_owned()),
            font_size: self.size,
            font_weight: self.weight.map(|weight| weight.to_string()),
            font_style: None,
        }
    }
}

/// Vertical seat of a label before any group rotation.
#[derive(Clone, Copy)]
pub enum LabelBaseline {
    Alphabetic,
    Middle,
    Hanging,
    Top,
    Bottom,
}

/// Positions one plain text row, retaining the measured bounds in its own coordinates.
/// Top and bottom seats are converted to alphabetic baselines using the same font metrics.
pub fn label<'a>(
    text: &'a str,
    at: Point,
    anchor: SceneTextAnchor,
    baseline: LabelBaseline,
    style: LabelStyle<'a>,
    measurer: &dyn TextMeasurer,
) -> Result<Option<PositionedLabel<'a>>> {
    if text.is_empty() || style.size == 0.0 {
        return Ok(None);
    }
    if !at.is_finite() || !style.size.is_finite() || canonicalize_number(style.size) <= 0.0 {
        return Err(unsupported("unresolved family text geometry"));
    }
    let measured = style.measurement_style();
    let (left, right) = measurer.measure_svg_text_bbox_x_with_ascii_overhang(text, &measured);
    let advance = measurer.measure_svg_text_computed_length_px(text, &measured);
    let height = measurer.measure_svg_raw_text_bbox_height_px(text, &measured);
    let (ascent, descent) = svg_title_bbox_vertical_extents_px(&measured);
    let (top, bottom) = measurer
        .measure_svg_raw_text_bbox_y_offset_px(text, &measured)
        .map_or((-ascent, descent), |y| (y, y + height));
    let center = at.x
        + match anchor {
            SceneTextAnchor::Start => advance / 2.0,
            SceneTextAnchor::Middle => 0.0,
            SceneTextAnchor::End => -advance / 2.0,
        };
    let (y, baseline, top, bottom) = match baseline {
        LabelBaseline::Middle => {
            let top = measurer
                .measure_svg_raw_text_middle_bbox_y_offset_px(text, &measured)
                .unwrap_or(-height / 2.0);
            (at.y, SceneTextBaseline::Middle, top, top + height)
        }
        LabelBaseline::Alphabetic => (at.y, SceneTextBaseline::Alphabetic, top, bottom),
        LabelBaseline::Hanging => {
            let offset = measurer
                .measure_svg_raw_text_hanging_bbox_y_offset_px(text, &measured)
                .unwrap_or(-style.size / 4.0);
            (
                at.y + offset - top,
                SceneTextBaseline::Alphabetic,
                top,
                bottom,
            )
        }
        LabelBaseline::Top => (at.y - top, SceneTextBaseline::Alphabetic, top, bottom),
        LabelBaseline::Bottom => (at.y - bottom, SceneTextBaseline::Alphabetic, top, bottom),
    };
    let bounds = Rect::new(center - left, y + top, center + right, y + bottom);
    if !bounds.is_finite() || bounds.width() < 0.0 || bounds.height() < 0.0 {
        return Err(unsupported("non-finite family text bounds"));
    }
    Ok(Some(PositionedLabel {
        run: SceneTextRun {
            text,
            position: [at.x, y],
            dy: 0.0,
        },
        anchor,
        baseline,
        style,
        bounds,
        advance,
        text_length: None,
    }))
}

/// One owned seat and borrowed string, with an optional horizontal glyph fit.
pub struct PositionedLabel<'a> {
    run: SceneTextRun<'a>,
    anchor: SceneTextAnchor,
    baseline: SceneTextBaseline,
    style: LabelStyle<'a>,
    bounds: Rect,
    advance: f64,
    text_length: Option<f64>,
}

impl PositionedLabel<'_> {
    pub fn bounds(&self) -> Rect {
        self.bounds
    }

    /// Fits the measured horizontal ink and advance about the original anchor.
    pub fn fit_width(mut self, available: f64) -> Result<Self> {
        let width = self.bounds.width().max(self.advance);
        if width > available && self.advance > 0.0 {
            let scale = available / width;
            let length = self.advance * scale;
            if !length.is_finite() || canonicalize_number(length) <= 0.0 {
                return Err(unsupported("family text length"));
            }
            let anchor = self.run.position[0];
            self.bounds.x0 = anchor + (self.bounds.x0 - anchor) * scale;
            self.bounds.x1 = anchor + (self.bounds.x1 - anchor) * scale;
            self.text_length = Some(length);
        }
        Ok(self)
    }

    fn project<'a>(&'a self, families: &'a [SceneFontFamily<'a>]) -> SceneItem<'a> {
        let style = SceneTextStyle {
            families,
            size: self.style.size,
            weight: self.style.weight,
            style: FontStyle::Normal,
            fill: self.style.fill,
        };
        let reserved_bounds = Some(scene_box(self.bounds));
        match self.text_length {
            Some(length) => SceneItem::TextRuns(SceneTextRuns {
                runs: std::slice::from_ref(&self.run),
                anchor: self.anchor,
                baseline: self.baseline,
                style,
                text_length: Some(length),
                reserved_bounds,
            }),
            None => SceneItem::Text(SceneText {
                text: self.run.text,
                position: self.run.position,
                dy: self.run.dy,
                anchor: self.anchor,
                baseline: self.baseline,
                style,
                reserved_bounds,
            }),
        }
    }
}

pub fn rotation(at: Point, degrees: f64) -> Result<(SceneGroupEffects, Affine)> {
    if !at.is_finite() || !degrees.is_finite() {
        return Err(unsupported("non-finite family text transform"));
    }
    let theta = degrees.to_radians();
    let (sin, cos) = theta.sin_cos();
    let effect = SceneGroupEffects {
        transform: Some(SceneGroupTransform {
            columns: [[cos, sin], [-sin, cos]],
            translation: [at.x, at.y],
        }),
        ..Default::default()
    };
    Ok((effect, Affine::new([cos, sin, -sin, cos, at.x, at.y])))
}

/// Keeps native path commands and group identities alive until the borrowed scene is consumed.
pub struct PositionedGroup<'a> {
    pub id: Cow<'a, str>,
    pub role: SceneRole,
    pub effects: Option<SceneGroupEffects>,
    pub interaction: Option<SceneInteraction<'a>>,
    items: Vec<PositionedItem<'a>>,
}

enum PositionedItem<'a> {
    Primitive(SceneItem<'a>),
    Path(Vec<ScenePathCommand>, ScenePaint),
    Label(PositionedLabel<'a>),
}

impl<'a> PositionedGroup<'a> {
    pub fn new(id: impl Into<Cow<'a, str>>, role: SceneRole) -> Self {
        Self {
            id: id.into(),
            role,
            effects: None,
            interaction: None,
            items: Vec::new(),
        }
    }

    pub fn push(&mut self, item: SceneItem<'a>) {
        self.items.push(PositionedItem::Primitive(item));
    }

    pub fn push_label(&mut self, label: PositionedLabel<'a>) {
        self.items.push(PositionedItem::Label(label));
    }

    pub fn path(&mut self, commands: Vec<ScenePathCommand>, paint: ScenePaint) {
        self.items.push(PositionedItem::Path(commands, paint));
    }

    pub fn line(&mut self, from: [f64; 2], to: [f64; 2], stroke: SceneStroke) {
        self.path(
            vec![ScenePathCommand::MoveTo(from), ScenePathCommand::LineTo(to)],
            ScenePaint {
                fill: None,
                stroke: Some(stroke),
            },
        );
    }
}

pub fn with_scene<T>(
    groups: &[PositionedGroup<'_>],
    viewport: SceneViewport,
    metadata: SceneMetadata<'_>,
    meter: &OperationWorkMeter,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    meter.charge_emit_work(groups.len())?;
    // Resolve each font stack once before exposing the scene to any terminal consumer.
    let mut stacks = BTreeMap::new();
    for group in groups {
        meter.charge_emit_work(group.items.len())?;
        for item in &group.items {
            if let PositionedItem::Label(label) = item {
                let family = label.style.family;
                if let std::collections::btree_map::Entry::Vacant(entry) = stacks.entry(family) {
                    meter.charge_emit_work(1 + family.len().div_ceil(32))?;
                    entry.insert(
                        parse_css_font_stack(family)
                            .ok_or_else(|| unsupported("unresolved family font stack"))?,
                    );
                }
            }
        }
    }
    let fonts = stacks
        .iter()
        .map(|(&family, stack)| {
            let families = stack
                .resolved_families()
                .map(|(name, generic)| {
                    generic.map_or(SceneFontFamily::Named(name), SceneFontFamily::Generic)
                })
                .collect::<Vec<_>>();
            (family, families)
        })
        .collect::<BTreeMap<_, _>>();
    let items = groups
        .iter()
        .map(|group| {
            group
                .items
                .iter()
                .map(|item| {
                    Ok(match item {
                        PositionedItem::Primitive(item) => *item,
                        PositionedItem::Path(commands, paint) => {
                            meter.charge_emit_work(commands.len())?;
                            SceneItem::Path(ScenePath {
                                commands,
                                paint: *paint,
                                start_marker: None,
                                end_marker: None,
                            })
                        }
                        PositionedItem::Label(label) => label.project(&fonts[label.style.family]),
                    })
                })
                .collect::<Result<Vec<_>>>()
        })
        .collect::<Result<Vec<_>>>()?;
    let views = groups
        .iter()
        .zip(&items)
        .map(|(group, items)| SceneGroup {
            id: SvgId::new(&group.id),
            role: group.role,
            effects: group.effects.as_ref(),
            interaction: group.interaction.as_ref(),
            items,
        })
        .collect::<Vec<_>>();
    meter.checkpoint(OperationPhase::Emit)?;
    visit(&PaintScene {
        viewport,
        metadata,
        markers: &[],
        groups: &views,
    })
}
