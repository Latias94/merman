//! Borrowed vector paint for the NativeCompact renderer.
//!
//! Family adapters own preparation, placement, text measurement, and any retained storage.
//! This module accepts only already resolved paint and never decodes or transforms SVG.

use std::fmt::{self, Write};

use merman_model::OperationPhase;

use crate::number_format::{CanonicalNumber, canonical_number, canonicalize_number};
use crate::resources::OperationWorkMeter;
use crate::svg_css::SvgId;
use crate::svg_output::{BoundedSvgOutput, SVG_TYPOGRAPHY_DEFAULTS, SvgOutput, XmlTextOutput};
use crate::text::{FontStyle, GenericFontFamily};
use crate::xml::{escape_attr_display, is_xml_1_0_char};
use crate::{Error, Result};

pub use merman_markup::theme_color::RgbaChannels as SceneColor;

pub mod draw_list;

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
    #[cfg(feature = "text-layout")]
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

    fn viewport_clip(&self) -> Option<SceneBox> {
        match *self {
            Self::ViewportPath { clip, .. } | Self::ViewportRect { clip, .. } => Some(clip),
            _ => None,
        }
    }
}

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

#[cfg(feature = "text-layout")]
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

/// Emits the complete SVG through the existing exact-byte sink under the caller's operation.
///
/// Dimensions and the resolved canvas must already reflect the family's root policy. The root,
/// optional metadata, and optional canvas are each written here once. The result is not a
/// standalone portability or native export receipt. The caller still owns terminal admission.
pub fn write_svg(
    scene: &PaintScene<'_>,
    diagram_id: SvgId<'_>,
    meter: &OperationWorkMeter,
) -> Result<String> {
    write_svg_with_edge_layers(scene, diagram_id, meter, SceneEdgeLayers::default())
}

/// Emits the same compact scene with optional surface-aware passes for its edge paths.
pub fn write_svg_with_edge_layers(
    scene: &PaintScene<'_>,
    diagram_id: SvgId<'_>,
    meter: &OperationWorkMeter,
    layers: SceneEdgeLayers<'_>,
) -> Result<String> {
    let estimated_items: usize = scene
        .groups
        .iter()
        .map(|group| group.items.len())
        .sum::<usize>()
        .saturating_add(scene.markers.len());
    let mut writer = SceneSvgWriter::new(diagram_id, meter, scene.markers.len());
    writer
        .out
        .hint_additional_capacity(estimated_items.saturating_mul(200).saturating_add(512));
    writer.out.observe_operation()?;
    writer.root(scene, layers)?;
    writer.out.finish()
}

enum CachedFontFamily {
    Generic(GenericFontFamily),
    Named(String),
}

impl CachedFontFamily {
    fn matches(&self, other: SceneFontFamily<'_>) -> bool {
        match (self, other) {
            (Self::Generic(left), SceneFontFamily::Generic(right)) => *left == right,
            (Self::Named(left), SceneFontFamily::Named(right)) => left == right,
            _ => false,
        }
    }

    fn from_scene(family: SceneFontFamily<'_>) -> Self {
        match family {
            SceneFontFamily::Generic(generic) => Self::Generic(generic),
            SceneFontFamily::Named(name) => Self::Named(name.to_owned()),
        }
    }
}

struct CachedFontFamilies {
    families: Vec<CachedFontFamily>,
    escaped_attr: String,
}

impl CachedFontFamilies {
    fn matches(&self, families: &[SceneFontFamily<'_>]) -> bool {
        self.families.len() == families.len()
            && self
                .families
                .iter()
                .zip(families.iter())
                .all(|(cached, candidate)| cached.matches(*candidate))
    }
}

struct SceneSvgWriter<'a, 'id> {
    out: BoundedSvgOutput<'a>,
    meter: &'a OperationWorkMeter,
    scope: SvgId<'id>,
    marker_count: usize,
    elements: usize,
    cached_font_families: Option<CachedFontFamilies>,
    numbers: [CachedDecimal; DECIMAL_CACHE_SIZE],
}

#[derive(Clone, Copy)]
struct WindowRef {
    group: usize,
    item: usize,
    has_mask: bool,
}

struct AttributeVote<T> {
    candidate: Option<T>,
    balance: usize,
    matches: usize,
    total: usize,
}

impl<T> Default for AttributeVote<T> {
    fn default() -> Self {
        Self {
            candidate: None,
            balance: 0,
            matches: 0,
            total: 0,
        }
    }
}

impl<T: Copy + PartialEq> AttributeVote<T> {
    fn observe<const VERIFY: bool>(&mut self, value: T) {
        let matches = self.candidate == Some(value);
        if VERIFY {
            self.matches += usize::from(matches);
        } else if self.balance == 0 {
            self.candidate = Some(value);
            self.balance = 1;
        } else if matches {
            self.balance += 1;
        } else {
            self.balance -= 1;
        }
        if !VERIFY {
            self.total += 1;
        }
    }

    fn unanimous(&self) -> bool {
        self.balance == self.total
    }

    fn finish_unanimous(&mut self) {
        self.matches = self.total;
    }

    fn shared(&self) -> Option<T> {
        self.candidate
            .filter(|_| self.matches >= 2 && self.matches >= self.total.div_ceil(2))
    }
}

#[derive(Default)]
struct GroupAttributes<'a> {
    fill: AttributeVote<Option<SceneColor>>,
    stroke: AttributeVote<Option<SceneColor>>,
    width: AttributeVote<f64>,
    families: AttributeVote<&'a [SceneFontFamily<'a>]>,
    size: AttributeVote<f64>,
    style: AttributeVote<FontStyle>,
    weight: AttributeVote<Option<u16>>,
    implicit_weight: bool,
    anchor: AttributeVote<SceneTextAnchor>,
    markers: [Option<SceneMarkerRef>; 2],
}

impl<'a> GroupAttributes<'a> {
    fn collect(
        items: &'a [SceneItem<'a>],
        meter: &OperationWorkMeter,
        allow_markers: bool,
    ) -> Result<Self> {
        let mut attributes = Self::default();
        if items.len() < 2 {
            return Ok(attributes);
        }

        // Windows emit inline clip and mask geometry whose paint must remain independent.
        meter.charge_emit_work(items.len().saturating_mul(3))?;
        if allow_markers && let SceneItem::Path(path) = items[0] {
            attributes.markers = [path.start_marker, path.end_marker];
        }
        // Find majority candidates using constant storage, then verify their frequencies.
        let independent_paint = attributes.scan::<false>(items, true, meter)?;
        if independent_paint {
            attributes.fill = AttributeVote::default();
            attributes.stroke = AttributeVote::default();
            attributes.width = AttributeVote::default();
        }
        if attributes.unanimous() {
            // The balance reaches the total only if every observation matches the first.
            // Unobserved attributes and single observations cannot produce a shared value.
            for _ in (0..items.len()).step_by(64) {
                meter.checkpoint(OperationPhase::Emit)?;
            }
            attributes.finish_unanimous();
        } else {
            attributes.scan::<true>(items, !independent_paint, meter)?;
        }
        Ok(attributes)
    }

    fn unanimous(&self) -> bool {
        self.fill.unanimous()
            && self.stroke.unanimous()
            && self.width.unanimous()
            && self.families.unanimous()
            && self.size.unanimous()
            && self.style.unanimous()
            && self.weight.unanimous()
            && self.anchor.unanimous()
    }

    fn finish_unanimous(&mut self) {
        self.fill.finish_unanimous();
        self.stroke.finish_unanimous();
        self.width.finish_unanimous();
        self.families.finish_unanimous();
        self.size.finish_unanimous();
        self.style.finish_unanimous();
        self.weight.finish_unanimous();
        self.anchor.finish_unanimous();
    }

    fn scan<const VERIFY: bool>(
        &mut self,
        items: &[SceneItem<'a>],
        allow_paint: bool,
        meter: &OperationWorkMeter,
    ) -> Result<bool> {
        let mut independent_paint = false;
        for (index, item) in items.iter().enumerate() {
            if index.is_multiple_of(64) {
                meter.checkpoint(OperationPhase::Emit)?;
            }
            if !VERIFY {
                independent_paint |= matches!(item, SceneItem::WindowedPath { .. });
                if self.markers != [None; 2]
                    && !matches!(item, SceneItem::Path(path)
                        if [path.start_marker, path.end_marker] == self.markers)
                {
                    self.markers = [None; 2];
                }
            }
            let paint = match *item {
                SceneItem::Rect(rect) | SceneItem::ViewportRect { rect, .. } => rect.paint,
                SceneItem::Circle(circle) => circle.paint,
                SceneItem::Ellipse(ellipse) => ellipse.paint,
                SceneItem::Polygon(polygon) => polygon.paint,
                SceneItem::Path(path)
                | SceneItem::ViewportPath { path, .. }
                | SceneItem::WindowedPath { path, .. } => path.paint,
                SceneItem::Text(text) => self.text::<VERIFY>(text.style, text.anchor, true),
                SceneItem::TextRuns(text) => self.text::<VERIFY>(text.style, text.anchor, true),
                #[cfg(feature = "text-layout")]
                SceneItem::TextWithFontStack { text, .. } => {
                    self.text::<VERIFY>(text.style, text.anchor, false)
                }
            };
            if allow_paint {
                self.fill.observe::<VERIFY>(paint.fill);
                self.stroke
                    .observe::<VERIFY>(paint.stroke.map(|stroke| stroke.color));
                if let Some(stroke) = paint.stroke {
                    self.width.observe::<VERIFY>(stroke.width);
                }
            }
        }
        Ok(independent_paint)
    }

    fn text<const VERIFY: bool>(
        &mut self,
        style: SceneTextStyle<'a>,
        anchor: SceneTextAnchor,
        typed_family: bool,
    ) -> ScenePaint {
        // Bound comparisons independently of the later serialization validation.
        if typed_family
            && style.families.len() <= 32
            && style.families.iter().all(|family| match family {
                SceneFontFamily::Generic(_) => true,
                SceneFontFamily::Named(name) => name.len() <= 256,
            })
        {
            self.families.observe::<VERIFY>(style.families);
        }
        self.size.observe::<VERIFY>(style.size);
        self.style.observe::<VERIFY>(style.style);
        self.weight.observe::<VERIFY>(style.weight);
        self.implicit_weight |= style.weight.is_none();
        self.anchor.observe::<VERIFY>(anchor);
        ScenePaint {
            fill: Some(style.fill),
            stroke: None,
        }
    }

    fn weight(&self) -> Option<u16> {
        if self.implicit_weight {
            None
        } else {
            self.weight.shared().flatten()
        }
    }
}

fn text_anchor_attribute(anchor: SceneTextAnchor) -> &'static str {
    match anchor {
        SceneTextAnchor::Start => "start",
        SceneTextAnchor::Middle => "middle",
        SceneTextAnchor::End => "end",
    }
}

// On a layered diagram, many coordinates share a row or a column. Cache the
// exact Display spelling for the duration of this document, with bounded storage.
const DECIMAL_CACHE_SIZE: usize = 256;

#[derive(Clone, Copy, Default)]
struct CachedDecimal {
    bits: u64,
    bytes: [u8; 32],
    len: usize,
}

impl fmt::Write for CachedDecimal {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        let end = self.len + value.len();
        self.bytes
            .get_mut(self.len..end)
            .ok_or(fmt::Error)?
            .copy_from_slice(value.as_bytes());
        self.len = end;
        Ok(())
    }
}

struct PathOperand(CanonicalNumber);

impl fmt::Display for PathOperand {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.0.is_negative() {
            out.write_str(" ")?;
        }
        self.0.fmt(out)
    }
}

impl<'a, 'id> SceneSvgWriter<'a, 'id> {
    fn new(scope: SvgId<'id>, meter: &'a OperationWorkMeter, marker_count: usize) -> Self {
        Self {
            out: BoundedSvgOutput::new(meter),
            meter,
            scope,
            marker_count,
            elements: 0,
            cached_font_families: None,
            numbers: [CachedDecimal::default(); DECIMAL_CACHE_SIZE],
        }
    }

    fn output_error(&mut self) -> Error {
        self.out
            .checkpoint()
            .err()
            .unwrap_or_else(|| invalid("formatting failed"))
    }

    #[inline]
    fn write_str(&mut self, text: &str) -> Result<()> {
        if self.out.try_write_within_credit(text) {
            return Ok(());
        }
        self.out.write_str(text).map_err(|_| self.output_error())
    }

    fn emit(&mut self, arguments: fmt::Arguments<'_>) -> Result<()> {
        self.out
            .write_fmt(arguments)
            .map_err(|_| self.output_error())
    }

    #[inline]
    fn number(&mut self, number: CanonicalNumber) -> Result<()> {
        let bits = number.value().to_bits();
        let mixed = bits ^ (bits >> 14) ^ (bits >> 29) ^ (bits >> 48);
        let slot = &mut self.numbers[mixed as usize & (DECIMAL_CACHE_SIZE - 1)];
        if slot.len == 0 || slot.bits != bits {
            slot.len = 0;
            if number.write_decimal(slot).is_err() {
                slot.len = 0;
                return self.emit(format_args!("{number}"));
            }
            slot.bits = bits;
        }
        let text = std::str::from_utf8(&slot.bytes[..slot.len]).expect("decimal is UTF-8");
        if self.out.try_write_within_credit(text) {
            return Ok(());
        }
        self.out.write_str(text).map_err(|_| self.output_error())
    }

    #[inline]
    fn path_operands(&mut self, operator: &str, operands: &[CanonicalNumber]) -> Result<()> {
        self.write_str(operator)?;
        for (index, &number) in operands.iter().enumerate() {
            if index != 0 && !number.is_negative() {
                self.write_str(" ")?;
            }
            self.number(number)?;
        }
        Ok(())
    }

    #[inline]
    fn number_attributes(
        &mut self,
        element: &str,
        attributes: &[(&str, CanonicalNumber)],
    ) -> Result<()> {
        self.write_str(element)?;
        for &(prefix, number) in attributes {
            self.write_str(prefix)?;
            self.number(number)?;
        }
        self.write_str(r#"""#)
    }

    fn elements(&mut self, count: usize) -> Result<()> {
        self.meter.charge_emit_work(count)?;
        self.elements = self
            .elements
            .checked_add(count)
            .ok_or_else(|| invalid("element count overflow"))?;
        self.meter
            .preflight_svg_element_count(self.elements, OperationPhase::Emit)?;
        Ok(())
    }

    fn text_content(&mut self, text: &str) -> Result<()> {
        self.meter.charge_emit_work(text.len().div_ceil(64))?;
        // Leave long runs to the XML writer's chunked cancellation checks.
        if text.len() <= 128
            && text
                .as_bytes()
                .iter()
                .all(|&byte| (b' '..=b'~').contains(&byte) && !matches!(byte, b'&' | b'<' | b']'))
        {
            return self.write_str(text);
        }
        let written = XmlTextOutput::new(&mut self.out).write_str(text);
        written.map_err(|_| self.output_error())
    }

    fn root(&mut self, scene: &PaintScene<'_>, layers: SceneEdgeLayers<'_>) -> Result<()> {
        let viewport = scene.viewport;
        let scope = self.scope;
        let view_box = ViewBox::new(viewport.view_box)?;
        let [width, height] = positive_size(viewport.width, viewport.height)?;
        self.elements(1)?;
        self.emit(format_args!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" id="{scope}" viewBox="{view_box}" width="{width}" height="{height}" style="{SVG_TYPOGRAPHY_DEFAULTS}""#
        ))?;
        if scene.metadata.title.is_some() {
            self.emit(format_args!(r#" aria-labelledby="{scope}-scene-title""#))?;
        }
        if scene.metadata.description.is_some() {
            self.emit(format_args!(
                r#" aria-describedby="{scope}-scene-description""#
            ))?;
        }
        self.write_str(">")?;
        if let Some(title) = scene.metadata.title {
            self.elements(1)?;
            self.emit(format_args!(r#"<title id="{scope}-scene-title">"#))?;
            self.text_content(title)?;
            self.write_str("</title>")?;
        }
        if let Some(description) = scene.metadata.description {
            self.elements(1)?;
            self.emit(format_args!(r#"<desc id="{scope}-scene-description">"#))?;
            self.text_content(description)?;
            self.write_str("</desc>")?;
        }
        if let Some(canvas) = viewport.canvas {
            let fill = checked_color(canvas)?;
            let rect = RectAttributes(viewport.view_box);
            self.elements(1)?;
            self.emit(format_args!(
                r#"<rect {rect} aria-hidden="true" pointer-events="none" data-scene-role="canvas""#
            ))?;
            self.color("fill", fill)?;
            self.write_str("/>")?;
        }
        if !scene.markers.is_empty() || !layers.clips.is_empty() {
            self.elements(1)?;
            self.write_str("<defs>")?;
            for (index, marker) in scene.markers.iter().enumerate() {
                self.marker(index, *marker)?;
            }
            self.meter.charge_emit_work(layers.clips.len())?;
            for (index, clip) in layers.clips.iter().enumerate() {
                if let Some(clip) = clip {
                    self.surface_clip(index, *clip)?;
                }
            }
            self.write_str("</defs>")?;
        }
        let mut edge_layers = (!layers.paths.is_empty()).then(|| layers.paths.iter());
        let mut index = 0;
        for_each_paint_group(scene, |group| {
            let group_layers = if matches!(group.role, SceneRole::Edge) {
                edge_layers.as_mut()
            } else {
                None
            };
            self.group(index, group, layers.clips, group_layers)?;
            index += 1;
            Ok(())
        })?;
        if edge_layers.is_some_and(|mut paths| paths.next().is_some()) {
            return Err(invalid("edge layers refer to absent paths"));
        }
        self.write_str("</svg>")
    }

    fn group(
        &mut self,
        index: usize,
        group: SceneGroup<'_>,
        clips: &[Option<SceneSurfaceClip>],
        mut edge_layers: Option<&mut std::slice::Iter<'_, &[SceneEdgeLayer]>>,
    ) -> Result<()> {
        if group.items.is_empty() {
            self.meter.charge_emit_work(1)?;
            if let Some(effects) = group.effects {
                if let Some(clip) = effects.clip {
                    validate_box(clip)?;
                }
                if let Some(transform) = effects.transform {
                    group_transform_values(transform)?;
                }
                if let Some(opacity) = effects.opacity {
                    validate_group_opacity(opacity)?;
                }
            }
            return Ok(());
        }
        if let Some(clip) = group.effects.and_then(|effects| effects.clip) {
            self.group_clip(index, clip)?;
        }
        self.elements(1)?;
        let scope = self.scope;
        let role = group.role.as_str();
        self.emit(format_args!(r#"<g data-scene-role="{role}""#))?;
        if matches!(group.role, SceneRole::Depth) {
            self.write_str(r#" aria-hidden="true" pointer-events="none""#)?;
        }
        if let Some(id) = group.id {
            self.emit(format_args!(r#" id="{scope}-scene-group-{index}-{id}""#))?;
        }
        if let Some(effects) = group.effects {
            self.group_effect_attributes(index, effects)?;
        }
        let allow_markers = group.effects.is_none_or(|effects| effects.clip.is_none())
            && edge_layers.as_ref().is_none_or(|paths| {
                paths
                    .as_slice()
                    .get(..group.items.len())
                    .is_some_and(|rows| rows.iter().all(|row| row.is_empty()))
            });
        let attributes = GroupAttributes::collect(group.items, self.meter, allow_markers)?;
        self.inherited_attributes(&attributes)?;
        self.write_str(">")?;
        for (item_index, item) in group.items.iter().enumerate() {
            self.elements(1)?;
            let layers = if let Some(paths) = edge_layers.as_mut() {
                *paths
                    .next()
                    .ok_or_else(|| invalid("missing edge layer row"))?
            } else {
                &[]
            };
            match *item {
                SceneItem::Rect(rect) | SceneItem::ViewportRect { rect, .. } => {
                    self.rect(rect, &attributes)?
                }
                SceneItem::Circle(circle) => self.circle(circle, &attributes)?,
                SceneItem::Ellipse(ellipse) => self.ellipse(ellipse, &attributes)?,
                SceneItem::Polygon(polygon) => self.polygon(polygon, &attributes)?,
                SceneItem::Path(path) | SceneItem::ViewportPath { path, .. } => {
                    self.path(path, None, false, &attributes)?;
                    self.edge_overlays(path, None, false, clips, layers, &attributes)?;
                    continue;
                }
                SceneItem::WindowedPath { path, window } => {
                    let id = WindowRef {
                        group: index,
                        item: item_index,
                        has_mask: !window.circle_cutouts.is_empty(),
                    };
                    self.windowed_path(path, window, id)?;
                    self.edge_overlays(
                        path,
                        Some(id),
                        window.separate_markers,
                        clips,
                        layers,
                        &attributes,
                    )?;
                    continue;
                }
                SceneItem::Text(text) => self.text(text, &attributes)?,
                #[cfg(feature = "text-layout")]
                SceneItem::TextWithFontStack { text, font_family } => {
                    with_scene_font_stack(text, font_family, self.meter, |text| {
                        self.text(text, &attributes)
                    })?;
                }
                SceneItem::TextRuns(text) => self.text_runs(text, &attributes)?,
            }
            if !layers.is_empty() {
                return Err(invalid("edge layers require a path"));
            }
        }
        self.write_str("</g>")
    }

    fn inherited_attributes(&mut self, attributes: &GroupAttributes<'_>) -> Result<()> {
        match attributes.fill.shared() {
            Some(Some(fill)) => self.color_rgb("fill", checked_color(fill)?)?,
            Some(None) => self.write_str(r#" fill="none""#)?,
            None => {}
        }
        if let Some(stroke) = attributes.stroke.shared().flatten() {
            self.color_rgb("stroke", checked_color(stroke)?)?;
        }
        if let Some(width) = attributes.width.shared() {
            nonnegative(width)?;
            let width = canonical_number(width);
            self.emit(format_args!(r#" stroke-width="{width}""#))?;
        }
        if let Some(families) = attributes.families.shared() {
            self.font_families(families)?;
        }
        if let Some(size) = attributes.size.shared() {
            let size = positive(size)?;
            self.emit(format_args!(r#" font-size="{size}px""#))?;
        }
        if let Some(style) = attributes.style.shared() {
            let style = style.id();
            self.emit(format_args!(r#" font-style="{style}""#))?;
        }
        if let Some(weight) = attributes.weight() {
            self.font_weight(weight)?;
        }
        if let Some(anchor) = attributes.anchor.shared() {
            let anchor = text_anchor_attribute(anchor);
            self.emit(format_args!(r#" text-anchor="{anchor}""#))?;
        }
        self.markers(attributes.markers, [None; 2])
    }

    fn group_clip(&mut self, index: usize, clip: SceneBox) -> Result<()> {
        validate_box(clip)?;
        let [left, top, width, height] =
            [clip.x, clip.y, clip.width, clip.height].map(normalize_zero);
        let scope = self.scope;
        self.elements(3)?;
        self.emit(format_args!(
            r#"<defs><clipPath id="{scope}-scene-group-clip-{index}" clipPathUnits="userSpaceOnUse"><rect x="{left}" y="{top}" width="{width}" height="{height}"/></clipPath></defs>"#
        ))
    }

    fn surface_clip(&mut self, index: usize, clip: SceneSurfaceClip) -> Result<()> {
        validate_box(clip.bounds)?;
        nonnegative(clip.radius)?;
        let bounds = RectAttributes(clip.bounds);
        let radius = canonical_number(clip.radius);
        let scope = self.scope;
        self.elements(2)?;
        self.emit(format_args!(
            r#"<clipPath id="{scope}-scene-surface-{index}" clipPathUnits="userSpaceOnUse"><rect {bounds} rx="{radius}"/></clipPath>"#
        ))
    }

    fn group_effect_attributes(&mut self, index: usize, effects: &SceneGroupEffects) -> Result<()> {
        if let Some(transform) = effects.transform {
            let [scale_x, skew_y, skew_x, scale_y, offset_x, offset_y] =
                group_transform_values(transform)?.map(normalize_zero);
            self.emit(format_args!(
                r#" transform="matrix({scale_x} {skew_y} {skew_x} {scale_y} {offset_x} {offset_y})""#
            ))?;
        }
        if let Some(opacity) = effects.opacity {
            validate_group_opacity(opacity)?;
            let opacity = normalize_zero(opacity);
            self.emit(format_args!(r#" opacity="{opacity}""#))?;
        }
        if effects.clip.is_some() {
            let scope = self.scope;
            self.emit(format_args!(
                r##" clip-path="url(#{scope}-scene-group-clip-{index})""##
            ))?;
        }
        Ok(())
    }

    fn rect(&mut self, rect: SceneRect, attributes: &GroupAttributes<'_>) -> Result<()> {
        validate_box(rect.bounds)?;
        nonnegative(rect.radius)?;
        let SceneBox {
            x,
            y,
            width,
            height,
        } = rect.bounds;
        self.number_attributes(
            "<rect ",
            &[
                (r#"x=""#, canonical_number(x)),
                (r#"" y=""#, canonical_number(y)),
                (r#"" width=""#, canonical_number(width)),
                (r#"" height=""#, canonical_number(height)),
            ],
        )?;
        if rect.radius > 0.0 {
            let radius = canonical_number(rect.radius);
            self.emit(format_args!(r#" rx="{radius}" ry="{radius}""#))?;
        }
        self.paint(rect.paint, attributes)?;
        self.write_str("/>")
    }

    fn circle(&mut self, circle: SceneCircle, attributes: &GroupAttributes<'_>) -> Result<()> {
        let [cx, cy] = point(circle.center)?;
        let radius = positive(circle.radius)?;
        self.emit(format_args!(r#"<circle cx="{cx}" cy="{cy}" r="{radius}""#))?;
        self.paint(circle.paint, attributes)?;
        self.write_str("/>")
    }

    fn ellipse(&mut self, ellipse: SceneEllipse, attributes: &GroupAttributes<'_>) -> Result<()> {
        let [cx, cy] = point(ellipse.center)?;
        let [rx, ry] = positive_size(ellipse.radii[0], ellipse.radii[1])?;
        self.emit(format_args!(
            r#"<ellipse cx="{cx}" cy="{cy}" rx="{rx}" ry="{ry}""#
        ))?;
        self.paint(ellipse.paint, attributes)?;
        self.write_str("/>")
    }

    fn polygon(
        &mut self,
        polygon: ScenePolygon<'_>,
        attributes: &GroupAttributes<'_>,
    ) -> Result<()> {
        self.meter.charge_emit_work(polygon.points.len())?;
        if polygon.points.len() < 3 {
            return Err(invalid("polygon needs at least three points"));
        }
        self.write_str(r#"<polygon points=""#)?;
        let [dx, dy] = polygon.offset;
        for (index, &[point_x, point_y]) in polygon.points.iter().enumerate() {
            if index.is_multiple_of(64) {
                self.out.observe_operation()?;
            }
            let [translated_x, translated_y] = point([point_x + dx, point_y + dy])?;
            let separator = if index == 0 { "" } else { " " };
            self.emit(format_args!("{separator}{translated_x},{translated_y}"))?;
        }
        self.write_str(r#"""#)?;
        self.paint(polygon.paint, attributes)?;
        self.write_str("/>")
    }

    fn path(
        &mut self,
        path: ScenePath<'_>,
        window_id: Option<WindowRef>,
        marker_carrier: bool,
        attributes: &GroupAttributes<'_>,
    ) -> Result<()> {
        self.path_open(path.commands)?;
        if marker_carrier {
            self.emit(format_args!(
                r#" fill="none" stroke="none" aria-hidden="true""#
            ))?;
            if let Some(stroke) = path.paint.stroke {
                let width = canonical_number(stroke.width);
                self.emit(format_args!(r#" stroke-width="{width}""#))?;
            }
        } else {
            self.paint(path.paint, attributes)?;
            if path.paint.stroke.is_none()
                && (path.start_marker.is_some() || path.end_marker.is_some())
                && attributes.width.shared().is_some_and(|width| width != 1.0)
            {
                // Even a stroke-free path can scale its markers by stroke width.
                self.write_str(r#" stroke-width="1""#)?;
            }
        }
        self.markers([path.start_marker, path.end_marker], attributes.markers)?;
        if let Some(WindowRef {
            group,
            item,
            has_mask,
        }) = window_id
        {
            let scope = self.scope;
            self.emit(format_args!(
                r##" clip-path="url(#{scope}-scene-window-{group}-{item})""##
            ))?;
            if has_mask {
                self.emit(format_args!(
                    r##" mask="url(#{scope}-scene-circles-{group}-{item})""##
                ))?;
            }
        }
        self.write_str("/>")
    }

    fn markers(
        &mut self,
        markers: [Option<SceneMarkerRef>; 2],
        inherited: [Option<SceneMarkerRef>; 2],
    ) -> Result<()> {
        let scope = self.scope;
        for ((attribute, reference), inherited) in ["marker-start", "marker-end"]
            .into_iter()
            .zip(markers)
            .zip(inherited)
        {
            if reference != inherited
                && let Some(SceneMarkerRef(index)) = reference
            {
                if index >= self.marker_count {
                    return Err(invalid("path refers to an absent marker"));
                }
                self.emit(format_args!(
                    r##" {attribute}="url(#{scope}-scene-marker-{index})""##
                ))?;
            }
        }
        Ok(())
    }

    fn windowed_path(
        &mut self,
        path: ScenePath<'_>,
        window: SceneClipWindow<'_>,
        id: WindowRef,
    ) -> Result<()> {
        let WindowRef {
            group,
            item,
            has_mask,
        } = id;
        let scope = self.scope;
        self.elements(3 + usize::from(window.separate_markers))?;
        self.meter
            .charge_emit_work(window.cutouts.len().saturating_mul(5).saturating_add(5))?;
        crate::svg_output::cutout::write_defs(
            &mut self.out,
            format_args!("{scope}-scene-window-{group}-{item}"),
            window.frame,
            0.0,
            window.cutouts,
            self.meter,
        )?;
        if has_mask {
            let frame = crate::svg_output::cutout::clip_frame(window.frame, 0.0, window.cutouts)?;
            let frame = RectAttributes(SceneBox {
                x: frame.x0,
                y: frame.y0,
                width: frame.width(),
                height: frame.height(),
            });
            self.elements(3_usize.saturating_add(window.circle_cutouts.len()))?;
            self.emit(format_args!(
                r#"<defs><mask id="{scope}-scene-circles-{group}-{item}" maskUnits="userSpaceOnUse" {frame}><rect {frame} fill="white"/>"#
            ))?;
            for circle in window.circle_cutouts {
                self.meter.charge_emit_work(1)?;
                let [cx, cy] = point(circle.center)?;
                let radius = positive(circle.radius)?;
                self.emit(format_args!(
                    r#"<circle cx="{cx}" cy="{cy}" r="{radius}" fill="black"/>"#
                ))?;
            }
            self.write_str("</mask></defs>")?;
        }
        self.path_with_window(
            path,
            Some(id),
            window.separate_markers,
            &GroupAttributes::default(),
        )
    }

    fn path_with_window(
        &mut self,
        mut path: ScenePath<'_>,
        id: Option<WindowRef>,
        separate_markers: bool,
        attributes: &GroupAttributes<'_>,
    ) -> Result<()> {
        let carrier = separate_markers.then_some(path);
        if carrier.is_some() {
            path.start_marker = None;
            path.end_marker = None;
        }
        self.path(path, id, false, attributes)?;
        if let Some(carrier) = carrier {
            self.path(carrier, None, true, attributes)?;
        }
        Ok(())
    }

    fn edge_overlays(
        &mut self,
        path: ScenePath<'_>,
        id: Option<WindowRef>,
        separate_markers: bool,
        clips: &[Option<SceneSurfaceClip>],
        layers: &[SceneEdgeLayer],
        attributes: &GroupAttributes<'_>,
    ) -> Result<()> {
        let scope = self.scope;
        for layer in layers {
            let clip = layer.clip;
            if clips.get(clip).is_none_or(Option::is_none) {
                return Err(invalid("edge layer refers to an absent surface clip"));
            }
            let mut path = path;
            let Some(stroke) = &mut path.paint.stroke else {
                return Err(invalid("edge layers require a stroke"));
            };
            stroke.color = layer.color;
            path.start_marker = layer.start_marker;
            path.end_marker = layer.end_marker;
            self.elements(2 + usize::from(separate_markers))?;
            self.emit(format_args!(
                r##"<g aria-hidden="true" pointer-events="none" clip-path="url(#{scope}-scene-surface-{clip})">"##
            ))?;
            self.path_with_window(path, id, separate_markers, attributes)?;
            self.write_str("</g>")?;
        }
        Ok(())
    }

    fn marker(&mut self, index: usize, marker: SceneMarker<'_>) -> Result<()> {
        self.elements(2_usize.saturating_add(marker.extra_parts.len()))?;
        let scope = self.scope;
        let [width, height] = positive_size(marker.width, marker.height)?;
        let [reference_x, reference_y] = point(marker.reference)?;
        let units = match marker.units {
            SceneMarkerUnits::UserSpaceOnUse => "userSpaceOnUse",
            SceneMarkerUnits::StrokeWidth => "strokeWidth",
        };
        self.emit(format_args!(
            r#"<marker id="{scope}-scene-marker-{index}" markerWidth="{width}" markerHeight="{height}" refX="{reference_x}" refY="{reference_y}" markerUnits="{units}""#
        ))?;
        match marker.orient {
            SceneMarkerOrient::Auto => self.write_str(r#" orient="auto""#)?,
            SceneMarkerOrient::AutoStartReverse => {
                self.write_str(r#" orient="auto-start-reverse""#)?;
            }
            SceneMarkerOrient::Angle(degrees) => {
                let degrees = finite(degrees)?;
                self.emit(format_args!(r#" orient="{degrees}""#))?;
            }
        }
        if let Some(view_box) = marker.view_box {
            let view_box = ViewBox::new(view_box)?;
            self.emit(format_args!(r#" viewBox="{view_box}""#))?;
        }
        if marker.overflow_visible.unwrap_or(marker.round_stroke) {
            self.write_str(r#" overflow="visible""#)?;
        }
        self.write_str(">")?;
        for (commands, mut paint) in std::iter::once((marker.commands, marker.paint)).chain(
            marker
                .extra_parts
                .iter()
                .map(|part| (part.commands, part.paint)),
        ) {
            self.path_open(commands)?;
            if marker.round_stroke
                && let Some(stroke) = &mut paint.stroke
            {
                stroke.line_cap = SceneLineCap::Round;
                stroke.line_join = SceneLineJoin::Round;
            }
            self.paint(paint, &GroupAttributes::default())?;
            if marker.round_stroke && paint.stroke.is_none() {
                self.emit(format_args!(
                    r#" stroke-linecap="round" stroke-linejoin="round""#
                ))?;
            }
            self.write_str("/>")?;
        }
        self.write_str("</marker>")
    }

    fn path_open(&mut self, commands: &[ScenePathCommand]) -> Result<()> {
        self.meter.charge_emit_work(commands.len())?;
        if !matches!(commands.first(), Some(ScenePathCommand::MoveTo(_))) {
            return Err(invalid("path must start with MoveTo"));
        }
        self.write_str(r#"<path d=""#)?;
        let mut pen = [0.0; 2];
        let mut subpath = pen;
        for (index, command) in commands.iter().enumerate() {
            if index.is_multiple_of(64) {
                self.out.observe_operation()?;
            }
            match *command {
                ScenePathCommand::MoveTo(position) => {
                    let [x, y] = point(position)?;
                    self.path_operands("M", &[x, y])?;
                    subpath = position;
                    pen = position;
                }
                ScenePathCommand::LineTo(position) => {
                    let [x, y] = point(position)?;
                    if position[1] == pen[1] {
                        self.path_operands("H", &[x])?;
                    } else if position[0] == pen[0] {
                        self.path_operands("V", &[y])?;
                    } else {
                        self.path_operands("L", &[x, y])?;
                    }
                    pen = position;
                }
                ScenePathCommand::QuadTo { control, end } => {
                    let [cx, cy] = point(control)?;
                    let [end_x, end_y] = point(end)?;
                    self.path_operands("Q", &[cx, cy, end_x, end_y])?;
                    pen = end;
                }
                ScenePathCommand::CubicTo {
                    control1,
                    control2,
                    end,
                } => {
                    let [x1, y1] = point(control1)?;
                    let [x2, y2] = point(control2)?;
                    let [x, y] = point(end)?;
                    self.path_operands("C", &[x1, y1, x2, y2, x, y])?;
                    pen = end;
                }
                ScenePathCommand::ArcTo {
                    radii: [rx, ry],
                    x_axis_rotation_deg,
                    large_arc,
                    clockwise,
                    end,
                } => {
                    nonnegative(rx)?;
                    nonnegative(ry)?;
                    let [rx, ry] = [rx, ry].map(canonical_number);
                    let rotation = PathOperand(finite(x_axis_rotation_deg)?);
                    let [end_x, end_y] = point(end)?.map(PathOperand);
                    let [large_arc, sweep] = [large_arc, clockwise].map(u8::from);
                    self.emit(format_args!(
                        "A{rx} {ry}{rotation} {large_arc} {sweep}{end_x}{end_y}"
                    ))?;
                    pen = end;
                }
                ScenePathCommand::Close => {
                    self.write_str("Z")?;
                    pen = subpath;
                }
            }
        }
        self.write_str(r#"""#)
    }

    fn paint(&mut self, paint: ScenePaint, attributes: &GroupAttributes<'_>) -> Result<()> {
        self.fill(paint.fill, attributes.fill.shared())?;
        if let Some(stroke) = paint.stroke {
            nonnegative(stroke.width)?;
            self.inherited_color("stroke", stroke.color, attributes.stroke.shared().flatten())?;
            if attributes.width.shared() != Some(stroke.width) {
                let width = canonical_number(stroke.width);
                self.emit(format_args!(r#" stroke-width="{width}""#))?;
            }
            if let Some([on, off]) = stroke.dash {
                nonnegative(on)?;
                nonnegative(off)?;
                let [on, off] = [on, off].map(canonical_number);
                self.emit(format_args!(r#" stroke-dasharray="{on} {off}""#))?;
            }
            if let Some(cap) = match stroke.line_cap {
                SceneLineCap::Butt => None,
                SceneLineCap::Round => Some(r#" stroke-linecap="round""#),
                SceneLineCap::Square => Some(r#" stroke-linecap="square""#),
            } {
                self.write_str(cap)?;
            }
            if let Some(join) = match stroke.line_join {
                SceneLineJoin::Miter => None,
                SceneLineJoin::Round => Some(r#" stroke-linejoin="round""#),
                SceneLineJoin::Bevel => Some(r#" stroke-linejoin="bevel""#),
            } {
                self.write_str(join)?;
            }
        } else if attributes.stroke.shared().flatten().is_some() {
            self.write_str(r#" stroke="none""#)?;
        }
        Ok(())
    }

    fn fill(
        &mut self,
        fill: Option<SceneColor>,
        inherited: Option<Option<SceneColor>>,
    ) -> Result<()> {
        if let Some(fill) = fill {
            self.inherited_color("fill", fill, inherited.flatten())
        } else if inherited != Some(None) {
            self.write_str(r#" fill="none""#)
        } else {
            Ok(())
        }
    }

    fn inherited_color(
        &mut self,
        attribute: &'static str,
        color: SceneColor,
        inherited: Option<SceneColor>,
    ) -> Result<()> {
        let color = checked_color(color)?;
        if inherited.is_none_or(|inherited| {
            [color.red, color.green, color.blue] != [inherited.red, inherited.green, inherited.blue]
        }) {
            self.color_rgb(attribute, color)?;
        }
        self.color_opacity(attribute, color)
    }

    fn color(&mut self, attribute: &'static str, color: SceneColor) -> Result<()> {
        self.color_rgb(attribute, color)?;
        self.color_opacity(attribute, color)
    }

    fn color_rgb(&mut self, attribute: &'static str, color: SceneColor) -> Result<()> {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let rgb = [color.red, color.green, color.blue];
        if rgb.iter().all(|channel| channel.fract() == 0.0) {
            let [red, green, blue] = rgb.map(|channel| channel as u8);
            let hex = [
                b'#',
                HEX[(red >> 4) as usize],
                HEX[(red & 0x0f) as usize],
                HEX[(green >> 4) as usize],
                HEX[(green & 0x0f) as usize],
                HEX[(blue >> 4) as usize],
                HEX[(blue & 0x0f) as usize],
            ];
            let hex = std::str::from_utf8(&hex).expect("hex color is valid UTF-8");
            self.write_str(" ")?;
            self.write_str(attribute)?;
            self.write_str(r#"=""#)?;
            self.write_str(hex)?;
            self.write_str(r#"""#)?;
        } else {
            let [red, green, blue] = rgb.map(canonical_number);
            self.emit(format_args!(r#" {attribute}="rgb({red},{green},{blue})""#))?;
        }
        Ok(())
    }

    fn color_opacity(&mut self, attribute: &'static str, color: SceneColor) -> Result<()> {
        if color.alpha != 1.0 {
            let alpha = canonical_number(color.alpha);
            self.emit(format_args!(r#" {attribute}-opacity="{alpha}""#))?;
        }
        Ok(())
    }

    fn text(&mut self, text: SceneText<'_>, attributes: &GroupAttributes<'_>) -> Result<()> {
        let position = TextPosition(Some((point(text.position)?, finite(text.dy)?)));
        self.open_text(
            position,
            text.anchor,
            text.baseline,
            text.style,
            None,
            attributes,
        )?;
        self.text_content(text.text)?;
        self.write_str("</text>")
    }

    fn text_runs(
        &mut self,
        text: SceneTextRuns<'_>,
        attributes: &GroupAttributes<'_>,
    ) -> Result<()> {
        if text.runs.is_empty() {
            return Err(invalid("missing text runs"));
        }
        self.open_text(
            TextPosition(None),
            text.anchor,
            text.baseline,
            text.style,
            text.text_length,
            attributes,
        )?;
        for run in text.runs {
            self.elements(1)?;
            let [left, top] = point(run.position)?;
            let dy = finite(run.dy)?;
            self.emit(format_args!(r#"<tspan x="{left}" y="{top}" dy="{dy}">"#))?;
            self.text_content(run.text)?;
            self.write_str("</tspan>")?;
        }
        self.write_str("</text>")
    }

    fn open_text(
        &mut self,
        position: TextPosition,
        anchor: SceneTextAnchor,
        baseline: SceneTextBaseline,
        text_style: SceneTextStyle<'_>,
        text_length: Option<f64>,
        attributes: &GroupAttributes<'_>,
    ) -> Result<()> {
        let size = positive(text_style.size)?;
        let text_length = text_length.map(positive).transpose()?;
        let baseline_attributes = match baseline {
            SceneTextBaseline::Alphabetic => {
                r#" dominant-baseline="alphabetic" alignment-baseline="alphabetic""#
            }
            SceneTextBaseline::Central => {
                r#" dominant-baseline="central" alignment-baseline="central""#
            }
            SceneTextBaseline::Middle => {
                r#" dominant-baseline="middle" alignment-baseline="middle""#
            }
        };
        if let Some(([left, top], dy)) = position.0 {
            self.number_attributes(
                "<text",
                &[(r#" x=""#, left), (r#"" y=""#, top), (r#"" dy=""#, dy)],
            )?;
        } else {
            self.write_str("<text")?;
        }
        if attributes.anchor.shared() != Some(anchor) {
            let anchor = text_anchor_attribute(anchor);
            self.emit(format_args!(r#" text-anchor="{anchor}""#))?;
        }
        self.write_str(baseline_attributes)?;
        if attributes.families.shared() != Some(text_style.families) {
            self.font_families(text_style.families)?;
        }
        if attributes.size.shared() != Some(text_style.size) {
            self.emit(format_args!(r#" font-size="{size}px""#))?;
        }
        if attributes.style.shared() != Some(text_style.style) {
            let style = text_style.style.id();
            self.emit(format_args!(r#" font-style="{style}""#))?;
        }
        if let Some(weight) = text_style.weight
            && attributes.weight() != Some(weight)
        {
            self.font_weight(weight)?;
        }
        if let Some(length) = text_length {
            self.emit(format_args!(
                r#" textLength="{length}" lengthAdjust="spacingAndGlyphs""#
            ))?;
        }
        self.paint(
            ScenePaint {
                fill: Some(text_style.fill),
                stroke: None,
            },
            attributes,
        )?;
        self.write_str(">")
    }

    fn font_families(&mut self, families: &[SceneFontFamily<'_>]) -> Result<()> {
        self.write_str(r#" font-family=""#)?;
        let families = cached_font_families_attr(&mut self.cached_font_families, families)?;
        if self.out.write_str(families).is_err() {
            return Err(self.output_error());
        }
        self.write_str(r#"""#)
    }

    fn font_weight(&mut self, weight: u16) -> Result<()> {
        if !(1..=1000).contains(&weight) {
            return Err(invalid("invalid resolved font weight"));
        }
        self.emit(format_args!(r#" font-weight="{weight}""#))
    }
}

fn cached_font_families_attr<'c>(
    cache: &'c mut Option<CachedFontFamilies>,
    families: &[SceneFontFamily<'_>],
) -> Result<&'c str> {
    let hit = cache
        .as_ref()
        .is_some_and(|cached| cached.matches(families));
    if !hit {
        let validated = FontFamilies::new(families)?;
        let mut escaped_attr = String::new();
        write!(&mut escaped_attr, "{}", escape_attr_display(validated))
            .map_err(|_| invalid("formatting font stack failed"))?;
        *cache = Some(CachedFontFamilies {
            families: families
                .iter()
                .copied()
                .map(CachedFontFamily::from_scene)
                .collect(),
            escaped_attr,
        });
    }
    Ok(cache
        .as_ref()
        .expect("font family cache populated")
        .escaped_attr
        .as_str())
}

struct TextPosition(Option<([CanonicalNumber; 2], CanonicalNumber)>);

#[cold]
fn invalid(message: &'static str) -> Error {
    Error::InvalidModel {
        message: format!("compact paint scene: {message}"),
    }
}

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

fn validate_group_opacity(opacity: f64) -> Result<()> {
    if (0.0..=1.0).contains(&opacity) {
        Ok(())
    } else {
        Err(invalid("invalid group opacity"))
    }
}

fn normalize_zero(value: f64) -> f64 {
    if value == 0.0 { 0.0 } else { value }
}

fn checked_color(color: SceneColor) -> Result<SceneColor> {
    if [color.red, color.green, color.blue]
        .into_iter()
        .all(|channel| (0.0..=255.0).contains(&channel))
        && (0.0..=1.0).contains(&color.alpha)
    {
        Ok(color)
    } else {
        Err(invalid("invalid resolved color"))
    }
}

fn finite(value: f64) -> Result<CanonicalNumber> {
    if value.is_finite() {
        Ok(canonical_number(value))
    } else {
        Err(invalid("non-finite coordinate"))
    }
}

fn nonnegative(value: f64) -> Result<()> {
    if value.is_finite() && value >= 0.0 {
        Ok(())
    } else {
        Err(invalid("negative or non-finite length"))
    }
}

fn positive(value: f64) -> Result<CanonicalNumber> {
    let number = canonical_number(value);
    if number.value() > 0.0 {
        Ok(number)
    } else {
        Err(invalid("nonpositive or non-finite dimension"))
    }
}

fn point([x, y]: [f64; 2]) -> Result<[CanonicalNumber; 2]> {
    Ok([finite(x)?, finite(y)?])
}

fn positive_size(width: f64, height: f64) -> Result<[CanonicalNumber; 2]> {
    Ok([positive(width)?, positive(height)?])
}

fn validate_box(bounds: SceneBox) -> Result<()> {
    nonnegative(bounds.width)?;
    nonnegative(bounds.height)?;
    if (bounds.x + bounds.width).is_finite() && (bounds.y + bounds.height).is_finite() {
        Ok(())
    } else {
        Err(invalid("non-finite coordinate"))
    }
}

struct ViewBox([CanonicalNumber; 4]);

impl ViewBox {
    fn new(bounds: SceneBox) -> Result<Self> {
        validate_box(bounds)?;
        let [width, height] = positive_size(bounds.width, bounds.height)?;
        Ok(Self([finite(bounds.x)?, finite(bounds.y)?, width, height]))
    }
}

impl fmt::Display for ViewBox {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [x, y, width, height] = self.0;
        write!(out, "{x} {y} {width} {height}")
    }
}

struct RectAttributes(SceneBox);

impl fmt::Display for RectAttributes {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let SceneBox {
            x,
            y,
            width,
            height,
        } = self.0;
        let [x, y, width, height] = [x, y, width, height].map(canonical_number);
        write!(out, r#"x="{x}" y="{y}" width="{width}" height="{height}""#)
    }
}

struct FontFamilies<'a>(&'a [SceneFontFamily<'a>]);

impl<'a> FontFamilies<'a> {
    fn new(families: &'a [SceneFontFamily<'a>]) -> Result<Self> {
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
        Ok(Self(families))
    }
}

impl fmt::Display for FontFamilies<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, family) in self.0.iter().enumerate() {
            if index > 0 {
                out.write_str(", ")?;
            }
            match family {
                SceneFontFamily::Generic(family) => out.write_str(family.id())?,
                SceneFontFamily::Named(name) => cssparser::serialize_string(name, out)?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
