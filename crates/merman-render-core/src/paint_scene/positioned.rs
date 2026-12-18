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

pub fn checked_svg_color(color: SceneColor, reason: &'static str) -> Result<SceneColor> {
    color_channels_valid(color)
        .then_some(color)
        .ok_or_else(|| unsupported(reason))
}

pub fn svg_number(value: f64) -> bool {
    value.is_finite() && value.abs() <= f64::from(f32::MAX)
}

pub fn nonnegative_svg_number(value: f64) -> bool {
    value >= 0.0 && svg_number(value)
}

pub fn positive_svg_number(value: f64) -> bool {
    svg_number(value) && crate::number_format::canonicalize_number(value) > 0.0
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

/// Returns a positive-area clip box safe for both SVG and direct `usvg` export.
/// Zero-width or zero-height rectangles (including after `f32` export conversion) return `None`
/// so callers can omit empty clip subtrees.
pub fn non_zero_clip(bounds: Rect) -> Option<SceneBox> {
    if !bounds.is_finite() {
        return None;
    }
    let x = canonicalize_number(bounds.x0) as f32;
    let y = canonicalize_number(bounds.y0) as f32;
    let width = canonicalize_number(bounds.width()) as f32;
    let height = canonicalize_number(bounds.height()) as f32;
    let valid_f32 = x.is_finite()
        && y.is_finite()
        && width.is_finite()
        && height.is_finite()
        && width > 0.0
        && height > 0.0
        && (x + width) > x
        && (y + height) > y;
    valid_f32.then(|| scene_box(bounds))
}

/// Multiplies a color's alpha channel by a finite `[0.0, 1.0]` opacity factor.
pub fn opacity_color(color: SceneColor, opacity: f64) -> Result<SceneColor> {
    if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
        return Err(unsupported("invalid family opacity"));
    }
    Ok(SceneColor {
        alpha: color.alpha * opacity,
        ..color
    })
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

    pub const fn with_font_style(self, style: FontStyle) -> StyledLabelStyle<'a> {
        StyledLabelStyle { base: self, style }
    }
}

/// Font properties including italic/oblique style shared between measurement and the scene.
#[derive(Clone, Copy)]
pub struct StyledLabelStyle<'a> {
    pub base: LabelStyle<'a>,
    pub style: FontStyle,
}

impl<'a> StyledLabelStyle<'a> {
    pub fn from_text_style(style: &'a TextStyle, fill: SceneColor) -> Result<Self> {
        let base = LabelStyle::from_text_style(style, fill)?;
        let font_style = match style.font_style.as_deref().map(str::trim) {
            None | Some("") => FontStyle::Normal,
            Some(value) if value.eq_ignore_ascii_case("normal") => FontStyle::Normal,
            Some(value) if value.eq_ignore_ascii_case("italic") => FontStyle::Italic,
            Some(value) if value.eq_ignore_ascii_case("oblique") => FontStyle::Oblique,
            Some(_) => return Err(unsupported("unresolved family font style")),
        };
        Ok(Self {
            base,
            style: font_style,
        })
    }

    pub fn measurement_style(self) -> TextStyle {
        let mut measured = self.base.measurement_style();
        measured.font_style = match self.style {
            FontStyle::Normal => None,
            FontStyle::Italic => Some("italic".to_owned()),
            FontStyle::Oblique => Some("oblique".to_owned()),
        };
        measured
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
    label_styled(
        text,
        at,
        anchor,
        baseline,
        style.with_font_style(FontStyle::Normal),
        measurer,
    )
}

/// Positions one plain text row using a resolved `FontStyle` for both measurement and emission.
pub fn label_styled<'a>(
    text: &'a str,
    at: Point,
    anchor: SceneTextAnchor,
    baseline: LabelBaseline,
    style: StyledLabelStyle<'a>,
    measurer: &dyn TextMeasurer,
) -> Result<Option<PositionedLabel<'a>>> {
    if text.is_empty() || style.base.size == 0.0 {
        return Ok(None);
    }
    if !at.is_finite()
        || !style.base.size.is_finite()
        || canonicalize_number(style.base.size) <= 0.0
    {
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
                .unwrap_or(-style.base.size / 4.0);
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
        style: style.base,
        font_style: style.style,
        original_bounds: bounds,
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
    font_style: FontStyle,
    original_bounds: Rect,
    bounds: Rect,
    advance: f64,
    text_length: Option<f64>,
}

impl PositionedLabel<'_> {
    pub fn bounds(&self) -> Rect {
        self.bounds
    }

    /// Fits the measured horizontal ink and advance about the original anchor (shrink-only).
    /// Always derives from the natural measured metrics so repeated calls stay consistent.
    pub fn fit_width(mut self, available: f64) -> Result<Self> {
        let width = self.original_bounds.width().max(self.advance);
        if width > available && self.advance > 0.0 {
            let scale = available / width;
            let length = self.advance * scale;
            if !length.is_finite() || canonicalize_number(length) <= 0.0 {
                return Err(unsupported("family text length"));
            }
            let anchor = self.run.position[0];
            self.bounds.x0 = anchor + (self.original_bounds.x0 - anchor) * scale;
            self.bounds.x1 = anchor + (self.original_bounds.x1 - anchor) * scale;
            self.text_length = Some(length);
        } else {
            self.bounds = self.original_bounds;
            self.text_length = None;
        }
        Ok(self)
    }

    /// Scales the horizontal ink and advance (stretching or shrinking) to match `target_width`
    /// about the original anchor, matching SVG `textLength` + `lengthAdjust="spacingAndGlyphs"`.
    /// Always derives from the natural measured metrics so repeated calls stay idempotent.
    pub fn with_exact_width(mut self, target_width: f64) -> Result<Self> {
        if !target_width.is_finite()
            || canonicalize_number(target_width) <= 0.0
            || !self.advance.is_finite()
            || self.advance <= 0.0
        {
            return Err(unsupported("family exact text length"));
        }
        let scale = target_width / self.advance;
        if !scale.is_finite() || scale <= 0.0 {
            return Err(unsupported("family exact text length"));
        }
        let anchor = self.run.position[0];
        self.bounds.x0 = anchor + (self.original_bounds.x0 - anchor) * scale;
        self.bounds.x1 = anchor + (self.original_bounds.x1 - anchor) * scale;
        self.text_length = Some(target_width);
        Ok(self)
    }

    /// Overrides the reserved horizontal extents around the label center without applying SVG
    /// `textLength` scaling (used when layout already measured the row with `measure_svg_text_bbox_x`).
    pub fn with_reserved_horizontal_extents(mut self, left: f64, right: f64) -> Result<Self> {
        let left = left.max(0.0);
        let right = right.max(0.0);
        if !left.is_finite() || !right.is_finite() {
            return Err(unsupported("non-finite family text bounds"));
        }
        let center = self.run.position[0]
            + match self.anchor {
                SceneTextAnchor::Start => self.advance / 2.0,
                SceneTextAnchor::Middle => 0.0,
                SceneTextAnchor::End => -self.advance / 2.0,
            };
        let bounds = Rect::new(
            center - left,
            self.bounds.y0,
            center + right,
            self.bounds.y1,
        );
        if !bounds.is_finite() || bounds.width() < 0.0 {
            return Err(unsupported("non-finite family text bounds"));
        }
        self.original_bounds = bounds;
        self.bounds = bounds;
        Ok(self)
    }

    fn project<'a>(&'a self, families: &'a [SceneFontFamily<'a>]) -> SceneItem<'a> {
        let style = SceneTextStyle {
            families,
            size: self.style.size,
            weight: self.style.weight,
            style: self.font_style,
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
    Path {
        commands: Vec<ScenePathCommand>,
        paint: ScenePaint,
        start_marker: Option<SceneMarkerRef>,
        end_marker: Option<SceneMarkerRef>,
    },
    Polygon {
        points: Vec<[f64; 2]>,
        paint: ScenePaint,
    },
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

    pub fn with_effects(mut self, effects: SceneGroupEffects) -> Self {
        self.effects = Some(effects);
        self
    }

    pub fn push(&mut self, item: SceneItem<'a>) {
        self.items.push(PositionedItem::Primitive(item));
    }

    pub fn push_label(&mut self, label: PositionedLabel<'a>) {
        self.items.push(PositionedItem::Label(label));
    }

    pub fn path(&mut self, commands: Vec<ScenePathCommand>, paint: ScenePaint) {
        self.path_with_markers(commands, paint, None, None);
    }

    pub fn path_with_markers(
        &mut self,
        commands: Vec<ScenePathCommand>,
        paint: ScenePaint,
        start_marker: Option<SceneMarkerRef>,
        end_marker: Option<SceneMarkerRef>,
    ) {
        self.items.push(PositionedItem::Path {
            commands,
            paint,
            start_marker,
            end_marker,
        });
    }

    pub fn polygon(&mut self, points: Vec<[f64; 2]>, paint: ScenePaint) {
        self.items.push(PositionedItem::Polygon { points, paint });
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
    with_scene_and_markers(groups, &[], viewport, metadata, meter, visit)
}

pub fn with_scene_and_markers<T>(
    groups: &[PositionedGroup<'_>],
    markers: &[SceneMarker<'_>],
    viewport: SceneViewport,
    metadata: SceneMetadata<'_>,
    meter: &OperationWorkMeter,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    meter.charge_emit_work(groups.len().saturating_add(markers.len()))?;
    for marker in markers {
        meter.charge_emit_work(
            marker
                .commands
                .len()
                .saturating_add(marker.extra_parts.len()),
        )?;
        for part in marker.extra_parts {
            meter.charge_emit_work(part.commands.len())?;
        }
    }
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
                        PositionedItem::Path {
                            commands,
                            paint,
                            start_marker,
                            end_marker,
                        } => {
                            meter.charge_emit_work(commands.len())?;
                            SceneItem::Path(ScenePath {
                                commands,
                                paint: *paint,
                                start_marker: *start_marker,
                                end_marker: *end_marker,
                            })
                        }
                        PositionedItem::Polygon { points, paint } => {
                            meter.charge_emit_work(points.len())?;
                            SceneItem::Polygon(ScenePolygon {
                                points,
                                offset: [0.0, 0.0],
                                paint: *paint,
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
        markers,
        groups: &views,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::RenderResourcePolicy;
    use crate::text::TextMetrics;
    use std::cell::RefCell;

    struct RecordingMeasurer {
        styles: RefCell<Vec<Option<String>>>,
    }

    impl RecordingMeasurer {
        fn new() -> Self {
            Self {
                styles: RefCell::new(Vec::new()),
            }
        }
    }

    impl TextMeasurer for RecordingMeasurer {
        fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
            self.styles.borrow_mut().push(style.font_style.clone());
            let factor = if style.font_style.as_deref() == Some("italic") {
                1.1
            } else {
                1.0
            };
            TextMetrics {
                width: text.chars().count() as f64 * 10.0 * factor,
                height: style.font_size,
                line_count: 1,
            }
        }

        fn measure_svg_text_computed_length_px(&self, text: &str, style: &TextStyle) -> f64 {
            self.styles.borrow_mut().push(style.font_style.clone());
            let factor = if style.font_style.as_deref() == Some("italic") {
                1.1
            } else {
                1.0
            };
            text.chars().count() as f64 * 10.0 * factor
        }
    }

    #[test]
    fn styled_label_propagates_italic_to_measurement_and_scene() {
        let measurer = RecordingMeasurer::new();
        let text_style = TextStyle {
            font_family: Some("sans-serif".to_owned()),
            font_size: 14.0,
            font_weight: Some("bold".to_owned()),
            font_style: Some("italic".to_owned()),
        };
        let fill = SceneColor {
            red: 10.0,
            green: 20.0,
            blue: 30.0,
            alpha: 1.0,
        };
        let styled = StyledLabelStyle::from_text_style(&text_style, fill).unwrap();
        assert_eq!(styled.style, FontStyle::Italic);
        assert_eq!(
            styled.measurement_style().font_style.as_deref(),
            Some("italic")
        );

        let positioned = label_styled(
            "Italic",
            Point::new(50.0, 20.0),
            SceneTextAnchor::Middle,
            LabelBaseline::Alphabetic,
            styled,
            &measurer,
        )
        .unwrap()
        .unwrap();
        assert!(
            measurer
                .styles
                .borrow()
                .iter()
                .any(|s| s.as_deref() == Some("italic")),
            "expected measurement calls to receive italic font_style"
        );

        let mut group = PositionedGroup::new("lbl", SceneRole::Annotation);
        group.push_label(positioned);
        let meter = OperationWorkMeter::new(RenderResourcePolicy::default());
        let vp = SceneViewport {
            view_box: SceneBox {
                x: 0.0,
                y: 0.0,
                width: 100.0,
                height: 40.0,
            },
            width: 100.0,
            height: 40.0,
            canvas: None,
        };
        with_scene(&[group], vp, SceneMetadata::default(), &meter, |scene| {
            let SceneItem::Text(text) = scene.groups[0].items[0] else {
                panic!("expected SceneItem::Text");
            };
            assert_eq!(text.style.style, FontStyle::Italic);
            assert_eq!(text.style.weight, Some(700));
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn exact_width_stretches_and_shrinks_unlike_shrink_only_fit_width() {
        let measurer = RecordingMeasurer::new();
        let style = LabelStyle {
            family: "sans-serif",
            size: 14.0,
            weight: None,
            fill: SceneColor {
                red: 0.0,
                green: 0.0,
                blue: 0.0,
                alpha: 1.0,
            },
        };
        // "ABCD" advance = 40.0
        let base = label(
            "ABCD",
            Point::new(100.0, 20.0),
            SceneTextAnchor::Middle,
            LabelBaseline::Alphabetic,
            style,
            &measurer,
        )
        .unwrap()
        .unwrap();
        let stretched = base.with_exact_width(60.0).unwrap();
        assert_eq!(stretched.text_length, Some(60.0));
        assert!((stretched.bounds().width() - 60.0).abs() < 1e-6);
        // Repeated with_exact_width / fit_width calls derive from natural bounds and stay idempotent.
        let stretched_again = stretched.with_exact_width(60.0).unwrap();
        assert_eq!(stretched_again.text_length, Some(60.0));
        assert!((stretched_again.bounds().width() - 60.0).abs() < 1e-6);
        let fit_after_stretch = stretched_again.fit_width(60.0).unwrap();
        assert_eq!(fit_after_stretch.text_length, None);
        assert!((fit_after_stretch.bounds().width() - 40.0).abs() < 1e-6);

        let base2 = label(
            "ABCD",
            Point::new(100.0, 20.0),
            SceneTextAnchor::Middle,
            LabelBaseline::Alphabetic,
            style,
            &measurer,
        )
        .unwrap()
        .unwrap();
        let fit_wider = base2.fit_width(60.0).unwrap();
        assert_eq!(fit_wider.text_length, None);
    }

    #[test]
    fn non_zero_clip_opacity_polygon_and_markers_validate_cleanly() {
        assert!(non_zero_clip(Rect::new(0.0, 0.0, 0.0, 10.0)).is_none());
        assert!(non_zero_clip(Rect::new(0.0, 0.0, 10.0, 0.0)).is_none());
        // Positive in f64 but collapses to zero width after f32 conversion (16_777_216 + 1 == 16_777_216 in f32).
        assert!(non_zero_clip(Rect::new(16_777_216.0, 0.0, 16_777_217.0, 1.0)).is_none());
        assert!(non_zero_clip(Rect::new(0.0, 0.0, 4.0, 4.0)).is_some());

        let base = SceneColor {
            red: 12.0,
            green: 34.0,
            blue: 56.0,
            alpha: 0.5,
        };
        let half = opacity_color(base, 0.6).unwrap();
        assert!((half.alpha - 0.3).abs() < 1e-9);
        assert!(matches!(
            opacity_color(base, 1.5),
            Err(Error::UnsupportedSvgOutputProfile { .. })
        ));

        let mut group = PositionedGroup::new("poly", SceneRole::Node);
        group.polygon(
            vec![[0.0, 0.0], [10.0, 0.0], [5.0, 10.0]],
            ScenePaint::default(),
        );
        group.path_with_markers(
            vec![
                ScenePathCommand::MoveTo([0.0, 0.0]),
                ScenePathCommand::LineTo([10.0, 0.0]),
            ],
            ScenePaint::default(),
            Some(SceneMarkerRef(0)),
            None,
        );

        let marker_cmds = [
            ScenePathCommand::MoveTo([0.0, 0.0]),
            ScenePathCommand::LineTo([10.0, 5.0]),
            ScenePathCommand::LineTo([0.0, 10.0]),
            ScenePathCommand::Close,
        ];
        let marker = SceneMarker {
            width: 10.0,
            height: 10.0,
            reference: [5.0, 5.0],
            view_box: Some(SceneBox {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            }),
            units: SceneMarkerUnits::UserSpaceOnUse,
            orient: SceneMarkerOrient::Auto,
            round_stroke: false,
            overflow_visible: Some(true),
            commands: &marker_cmds,
            paint: ScenePaint::default(),
            extra_parts: &[],
        };
        let meter = OperationWorkMeter::new(RenderResourcePolicy::default());
        let vp = SceneViewport {
            view_box: SceneBox {
                x: 0.0,
                y: 0.0,
                width: 20.0,
                height: 20.0,
            },
            width: 20.0,
            height: 20.0,
            canvas: None,
        };
        with_scene_and_markers(
            &[group],
            &[marker],
            vp,
            SceneMetadata::default(),
            &meter,
            |scene| {
                assert_eq!(scene.markers.len(), 1);
                assert_eq!(scene.groups[0].items.len(), 2);
                assert!(matches!(scene.groups[0].items[0], SceneItem::Polygon(_)));
                let SceneItem::Path(path) = scene.groups[0].items[1] else {
                    panic!("expected SceneItem::Path");
                };
                assert_eq!(path.start_marker, Some(SceneMarkerRef(0)));
                Ok(())
            },
        )
        .unwrap();
    }
}
