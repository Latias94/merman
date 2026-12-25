//! Borrowed vector paint for the NativeCompact renderer.
//!
//! Family adapters own preparation, placement, text measurement, and any retained storage.
//! This module accepts only already resolved paint and never decodes or transforms SVG.

#[cfg(feature = "scene-svg-writer")]
use std::fmt;

#[cfg(any(feature = "scene-svg-writer", feature = "lean-draw-list"))]
use merman_model::OperationPhase;

#[cfg(feature = "lean-draw-list")]
use crate::number_format::canonicalize_number;
#[cfg(any(feature = "scene-svg-writer", feature = "lean-draw-list"))]
use crate::number_format::{CanonicalNumber, canonical_number};
#[cfg(any(feature = "scene-svg-writer", feature = "lean-draw-list"))]
use crate::resources::OperationWorkMeter;
use crate::svg_css::SvgId;
use crate::text::{FontStyle, GenericFontFamily};
use crate::{Error, Result};
#[cfg(any(feature = "scene-svg-writer", feature = "lean-draw-list"))]
use merman_model::text::is_xml_1_0_char;

pub use merman_model::css_color::RgbaChannels as SceneColor;

#[cfg(feature = "lean-draw-list")]
pub mod draw_list;
#[cfg(feature = "scene-svg-writer")]
mod svg_writer;
#[cfg(feature = "scene-svg-writer")]
pub use svg_writer::{write_svg, write_svg_with_edge_layers};

#[cfg(all(feature = "text-layout", feature = "root-svg"))]
#[doc(hidden)]
pub mod positioned;

/// A view of already positioned paint in painter order. No part is raw SVG or CSS.
#[derive(Debug)]
pub struct PaintScene<'a> {
    pub viewport: SceneViewport,
    pub metadata: SceneMetadata<'a>,
    pub markers: &'a [SceneMarker<'a>],
    pub groups: &'a [SceneGroup<'a>],
}

/// A box in diagram coordinates, including a possible negative origin.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneBox {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct SceneViewport {
    pub view_box: SceneBox,
    pub width: f64,
    pub height: f64,
    pub canvas: Option<SceneColor>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SceneMetadata<'a> {
    pub title: Option<&'a str>,
    pub description: Option<&'a str>,
}

#[derive(Debug, Clone, Copy)]
pub enum SceneRole {
    Depth,
    Node,
    Edge,
    EdgeLabel,
    Cluster,
    Note,
    Activation,
    Annotation,
}

impl SceneRole {
    #[cfg(feature = "scene-svg-writer")]
    const fn as_str(self) -> &'static str {
        match self {
            Self::Depth => "depth",
            Self::Node => "node",
            Self::Edge => "edge",
            Self::EdgeLabel => "edge-label",
            Self::Cluster => "cluster",
            Self::Note => "note",
            Self::Activation => "activation",
            Self::Annotation => "annotation",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SceneGroup<'a> {
    /// Optional local identity. The SVG writer prefixes it with the root ID and group ordinal.
    pub id: Option<SvgId<'a>>,
    pub role: SceneRole,
    pub effects: Option<&'a SceneGroupEffects>,
    pub interaction: Option<&'a SceneInteraction<'a>>,
    pub items: &'a [SceneItem<'a>],
}

/// Non-paint metadata for a semantic owner. The SVG writer does not emit it.
#[derive(Debug, Clone, Copy)]
pub struct SceneInteraction<'a> {
    pub owner_id: &'a str,
    pub href: Option<&'a str>,
    pub target: Option<&'a str>,
    pub tooltip: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SceneGroupEffects {
    pub transform: Option<SceneGroupTransform>,
    pub opacity: Option<f64>,
    /// A clip in the group's coordinates before applying its transform.
    pub clip: Option<SceneBox>,
}

#[derive(Debug, Clone, Copy)]
pub struct SceneGroupTransform {
    /// The images of the unit X and Y vectors, in that order.
    pub columns: [[f64; 2]; 2],
    pub translation: [f64; 2],
}

#[derive(Debug, Clone, Copy)]
pub enum SceneItem<'a> {
    Rect(SceneRect),
    Circle(SceneCircle),
    Ellipse(SceneEllipse),
    Polygon(ScenePolygon<'a>),
    Path(ScenePath<'a>),
    WindowedPath {
        path: ScenePath<'a>,
        window: SceneClipWindow<'a>,
    },
    Text(SceneText<'a>),
    TextRuns(SceneTextRuns<'a>),
    #[cfg(feature = "lean-text-layout")]
    TextWithFontStack {
        text: SceneText<'a>,
        font_family: &'a str,
    },
    ViewportPath {
        path: ScenePath<'a>,
        clip: SceneBox,
    },
    ViewportRect {
        rect: SceneRect,
        clip: SceneBox,
    },
}

impl<'a> SceneItem<'a> {
    pub fn with_path_commands(self, commands: &'a [ScenePathCommand]) -> Self {
        match self {
            Self::Path(path) => Self::Path(ScenePath { commands, ..path }),
            Self::ViewportPath { path, clip } => Self::ViewportPath {
                path: ScenePath { commands, ..path },
                clip,
            },
            item => item,
        }
    }

    #[cfg(any(feature = "scene-svg-writer", feature = "lean-draw-list"))]
    fn viewport_clip(&self) -> Option<SceneBox> {
        match *self {
            Self::ViewportPath { clip, .. } | Self::ViewportRect { clip, .. } => Some(clip),
            _ => None,
        }
    }
}

#[cfg(any(feature = "scene-svg-writer", feature = "lean-draw-list"))]
fn for_each_paint_group(
    scene: &PaintScene<'_>,
    mut paint: impl FnMut(SceneGroup<'_>) -> Result<()>,
) -> Result<()> {
    for group in scene.groups {
        if group.items.is_empty() {
            paint(*group)?;
            continue;
        }
        for (index, items) in group
            .items
            .chunk_by(|first, next| first.viewport_clip() == next.viewport_clip())
            .enumerate()
        {
            let effects;
            let effect_ref = if let Some(clip) = items[0].viewport_clip() {
                validate_box(clip)?;
                if matches!(group.role, SceneRole::Edge)
                    || group
                        .effects
                        .is_some_and(|effects| effects.opacity.is_some() || effects.clip.is_some())
                {
                    return Err(invalid(
                        "item viewports require a non-compositing label group",
                    ));
                }
                effects = SceneGroupEffects {
                    clip: Some(clip),
                    ..group.effects.copied().unwrap_or_default()
                };
                Some(&effects)
            } else {
                group.effects
            };
            paint(SceneGroup {
                id: if index == 0 { group.id } else { None },
                interaction: if index == 0 { group.interaction } else { None },
                effects: effect_ref,
                items,
                ..*group
            })?;
        }
    }
    Ok(())
}

#[cfg(all(
    feature = "lean-text-layout",
    any(feature = "scene-svg-writer", feature = "lean-draw-list")
))]
fn with_scene_font_stack<T>(
    text: SceneText<'_>,
    font_family: &str,
    meter: &OperationWorkMeter,
    paint: impl FnOnce(SceneText<'_>) -> Result<T>,
) -> Result<T> {
    meter.charge_emit_work(1 + font_family.len().div_ceil(32))?;
    let stack = crate::text::parse_css_font_stack(font_family)
        .ok_or_else(|| invalid("invalid resolved font stack"))?;
    let families: Vec<_> = stack
        .resolved_families()
        .map(|(name, generic)| {
            generic.map_or(SceneFontFamily::Named(name), SceneFontFamily::Generic)
        })
        .collect();
    paint(SceneText {
        style: SceneTextStyle {
            families: &families,
            ..text.style
        },
        ..text
    })
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ScenePaint {
    pub fill: Option<SceneColor>,
    pub stroke: Option<SceneStroke>,
}

#[derive(Debug, Clone, Copy)]
pub struct SceneStroke {
    pub color: SceneColor,
    pub width: f64,
    pub dash: Option<[f64; 2]>,
    pub line_cap: SceneLineCap,
    pub line_join: SceneLineJoin,
}

impl SceneStroke {
    pub const fn new(color: SceneColor, width: f64) -> Self {
        Self {
            color,
            width,
            dash: None,
            line_cap: SceneLineCap::Butt,
            line_join: SceneLineJoin::Miter,
        }
    }
}

/// Stroke endpoint cap style used by compact scenes and `DrawList`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SceneLineCap {
    /// Flat cap flush with the stroke endpoint.
    #[default]
    Butt,
    /// Semicircular cap extending past the stroke endpoint.
    Round,
    /// Square cap extending past the stroke endpoint by half the stroke width.
    Square,
}

/// Stroke corner join style used by compact scenes and `DrawList`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SceneLineJoin {
    /// Sharp corner join.
    #[default]
    Miter,
    /// Rounded corner join.
    Round,
    /// Flat beveled corner join.
    Bevel,
}

#[derive(Debug, Clone, Copy)]
pub struct SceneRect {
    pub bounds: SceneBox,
    pub radius: f64,
    pub paint: ScenePaint,
}

#[derive(Debug, Clone, Copy)]
pub struct SceneCircle {
    pub center: [f64; 2],
    pub radius: f64,
    pub paint: ScenePaint,
}

#[derive(Debug, Clone, Copy)]
pub struct SceneEllipse {
    pub center: [f64; 2],
    pub radii: [f64; 2],
    pub paint: ScenePaint,
}

#[derive(Debug, Clone, Copy)]
pub struct ScenePolygon<'a> {
    pub points: &'a [[f64; 2]],
    /// Diagram-space offset applied to each point without copying the outline.
    pub offset: [f64; 2],
    pub paint: ScenePaint,
}

#[derive(Debug, Clone, Copy)]
pub enum ScenePathCommand {
    MoveTo([f64; 2]),
    LineTo([f64; 2]),
    QuadTo {
        control: [f64; 2],
        end: [f64; 2],
    },
    CubicTo {
        control1: [f64; 2],
        control2: [f64; 2],
        end: [f64; 2],
    },
    /// An SVG elliptical arc with an x-axis rotation in degrees.
    ArcTo {
        radii: [f64; 2],
        x_axis_rotation_deg: f64,
        large_arc: bool,
        clockwise: bool,
        end: [f64; 2],
    },
    Close,
}

/// An index into the scene's marker table, not an authored fragment URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SceneMarkerRef(pub usize);

#[derive(Debug, Clone, Copy)]
pub struct ScenePath<'a> {
    pub commands: &'a [ScenePathCommand],
    pub paint: ScenePaint,
    pub start_marker: Option<SceneMarkerRef>,
    pub end_marker: Option<SceneMarkerRef>,
}

#[derive(Debug, Clone, Copy)]
pub struct SceneSurfaceClip {
    pub bounds: SceneBox,
    pub radius: f64,
}

/// An additional edge paint pass inside one of the scene's shared surface clips.
#[derive(Debug, Clone, Copy)]
pub struct SceneEdgeLayer {
    pub clip: usize,
    pub color: SceneColor,
    pub start_marker: Option<SceneMarkerRef>,
    pub end_marker: Option<SceneMarkerRef>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SceneEdgeLayers<'a> {
    pub clips: &'a [Option<SceneSurfaceClip>],
    /// When present, supplies one row for every item in `SceneRole::Edge` groups in paint order.
    pub paths: &'a [&'a [SceneEdgeLayer]],
}

/// Keeps the shaft inside the frame and subtracts the union of the cutouts.
#[derive(Debug, Clone, Copy)]
pub struct SceneClipWindow<'a> {
    pub frame: kurbo::Rect,
    pub cutouts: &'a [kurbo::Rect],
    pub circle_cutouts: &'a [SceneClipCircle],
    pub separate_markers: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct SceneClipCircle {
    pub center: [f64; 2],
    pub radius: f64,
}

#[derive(Debug, Clone, Copy)]
pub enum SceneMarkerUnits {
    UserSpaceOnUse,
    StrokeWidth,
}

#[derive(Debug, Clone, Copy)]
pub enum SceneMarkerOrient {
    Auto,
    AutoStartReverse,
    Angle(f64),
}

#[derive(Debug, Clone, Copy)]
pub struct SceneMarker<'a> {
    pub view_box: Option<SceneBox>,
    pub reference: [f64; 2],
    pub width: f64,
    pub height: f64,
    pub units: SceneMarkerUnits,
    pub orient: SceneMarkerOrient,
    /// Use round stroke caps and joins, and allow overflow by default.
    pub round_stroke: bool,
    pub commands: &'a [ScenePathCommand],
    pub paint: ScenePaint,
    pub extra_parts: &'a [SceneMarkerPart<'a>],
    pub overflow_visible: Option<bool>,
}

#[derive(Debug, Clone, Copy)]
pub struct SceneMarkerPart<'a> {
    pub commands: &'a [ScenePathCommand],
    pub paint: ScenePaint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneTextAnchor {
    Start,
    Middle,
    End,
}

#[derive(Debug, Clone, Copy)]
pub enum SceneTextBaseline {
    Alphabetic,
    Central,
    Middle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneFontFamily<'a> {
    Generic(GenericFontFamily),
    /// A logical family name, never an already-serialized CSS expression.
    Named(&'a str),
}

#[derive(Debug, Clone, Copy)]
pub struct SceneTextStyle<'a> {
    pub families: &'a [SceneFontFamily<'a>],
    pub size: f64,
    pub weight: Option<u16>,
    pub style: FontStyle,
    pub fill: SceneColor,
}

/// One positioned plain-text run. A family adapter owns line breaks and baseline placement.
#[derive(Debug, Clone, Copy)]
pub struct SceneText<'a> {
    pub text: &'a str,
    pub position: [f64; 2],
    pub dy: f64,
    pub anchor: SceneTextAnchor,
    pub baseline: SceneTextBaseline,
    pub style: SceneTextStyle<'a>,
    pub reserved_bounds: Option<SceneBox>,
}

/// A positioned span within a text object. Positions are in diagram coordinates.
#[derive(Debug, Clone, Copy)]
pub struct SceneTextRun<'a> {
    pub text: &'a str,
    pub position: [f64; 2],
    pub dy: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct SceneTextRuns<'a> {
    pub runs: &'a [SceneTextRun<'a>],
    pub anchor: SceneTextAnchor,
    pub baseline: SceneTextBaseline,
    pub style: SceneTextStyle<'a>,
    pub text_length: Option<f64>,
    pub reserved_bounds: Option<SceneBox>,
}

#[cfg(any(feature = "scene-svg-writer", feature = "lean-draw-list"))]
#[cold]
fn invalid(message: &'static str) -> Error {
    Error::InvalidModel {
        message: format!("compact paint scene: {message}"),
    }
}

#[cfg(any(feature = "scene-svg-writer", feature = "lean-draw-list"))]
fn group_transform_values(transform: SceneGroupTransform) -> Result<[f64; 6]> {
    let [[scale_x, skew_y], [skew_x, scale_y]] = transform.columns;
    let [offset_x, offset_y] = transform.translation;
    let values = [scale_x, skew_y, skew_x, scale_y, offset_x, offset_y];
    if values.into_iter().all(f64::is_finite) {
        Ok(values)
    } else {
        Err(invalid("non-finite group transform"))
    }
}

#[cfg(any(feature = "scene-svg-writer", feature = "lean-draw-list"))]
fn validate_group_opacity(opacity: f64) -> Result<()> {
    if (0.0..=1.0).contains(&opacity) {
        Ok(())
    } else {
        Err(invalid("invalid group opacity"))
    }
}

#[cfg(any(feature = "scene-svg-writer", feature = "lean-draw-list"))]
fn normalize_zero(value: f64) -> f64 {
    if value == 0.0 { 0.0 } else { value }
}

/// Returns `true` when RGB channels are in `0..=255` and alpha is in `0..=1` (all finite).
pub fn color_channels_valid(color: SceneColor) -> bool {
    [color.red, color.green, color.blue]
        .into_iter()
        .all(|channel| (0.0..=255.0).contains(&channel))
        && (0.0..=1.0).contains(&color.alpha)
}

/// Validates RGBA channels, returning an invalid-model error when out of range or non-finite.
#[cfg(any(feature = "scene-svg-writer", feature = "lean-draw-list"))]
pub fn checked_color(color: SceneColor) -> Result<SceneColor> {
    color_channels_valid(color)
        .then_some(color)
        .ok_or_else(|| invalid("invalid resolved color"))
}

/// Validates RGBA channels for compact projection, returning an unsupported-profile error on failure.
pub fn checked_compact_color(color: SceneColor, reason: &'static str) -> Result<SceneColor> {
    color_channels_valid(color)
        .then_some(color)
        .ok_or(Error::UnsupportedSvgOutputProfile {
            profile: crate::svg_output::SvgOutputProfile::NativeCompact,
            reason,
        })
}

#[cfg(any(feature = "scene-svg-writer", feature = "lean-draw-list"))]
fn finite(value: f64) -> Result<CanonicalNumber> {
    if value.is_finite() {
        Ok(canonical_number(value))
    } else {
        Err(invalid("non-finite coordinate"))
    }
}

#[cfg(any(feature = "scene-svg-writer", feature = "lean-draw-list"))]
fn nonnegative(value: f64) -> Result<()> {
    if value.is_finite() && value >= 0.0 {
        Ok(())
    } else {
        Err(invalid("negative or non-finite length"))
    }
}

#[cfg(any(feature = "scene-svg-writer", feature = "lean-draw-list"))]
fn positive(value: f64) -> Result<CanonicalNumber> {
    let number = canonical_number(value);
    if number.value() > 0.0 {
        Ok(number)
    } else {
        Err(invalid("nonpositive or non-finite dimension"))
    }
}

#[cfg(any(feature = "scene-svg-writer", feature = "lean-draw-list"))]
fn point([x, y]: [f64; 2]) -> Result<[CanonicalNumber; 2]> {
    Ok([finite(x)?, finite(y)?])
}

#[cfg(any(feature = "scene-svg-writer", feature = "lean-draw-list"))]
fn positive_size(width: f64, height: f64) -> Result<[CanonicalNumber; 2]> {
    Ok([positive(width)?, positive(height)?])
}

#[cfg(any(feature = "scene-svg-writer", feature = "lean-draw-list"))]
fn validate_box(bounds: SceneBox) -> Result<()> {
    nonnegative(bounds.width)?;
    nonnegative(bounds.height)?;
    if (bounds.x + bounds.width).is_finite() && (bounds.y + bounds.height).is_finite() {
        Ok(())
    } else {
        Err(invalid("non-finite coordinate"))
    }
}

#[cfg(any(feature = "scene-svg-writer", feature = "lean-draw-list"))]
fn validate_font_families(families: &[SceneFontFamily<'_>]) -> Result<()> {
    if families.is_empty()
        || families.len() > 32
        || families.iter().any(|family| match family {
            SceneFontFamily::Generic(_) => false,
            SceneFontFamily::Named(name) => {
                name.len() > 256
                    || name.trim().is_empty()
                    || name
                        .chars()
                        .any(|ch| ch.is_control() || !is_xml_1_0_char(ch))
            }
        })
    {
        return Err(invalid("invalid resolved font stack"));
    }
    Ok(())
}

#[cfg(all(test, feature = "scene-svg-writer", feature = "lean-draw-list"))]
mod tests;
