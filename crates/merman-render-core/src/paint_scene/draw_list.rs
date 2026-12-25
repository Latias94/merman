//! Owned, renderer-neutral projection of an admitted compact paint scene.

use std::io::Write;

use serde::{Deserialize, Deserializer, Serialize, de};

use super::*;
use crate::json_output::{buffer_layout_json, write_bounded_layout_json};

#[cfg(feature = "draw-list-binary")]
pub mod binary;
mod expand_markers;

#[cfg(all(feature = "draw-list-binary", any(test, feature = "draw-list-decode")))]
pub use binary::decode_draw_list_binary;
#[cfg(feature = "draw-list-binary")]
pub use binary::encode_paint_scene_binary;

pub use super::{SceneLineCap as DrawLineCap, SceneLineJoin as DrawLineJoin};

/// Current JSON schema version emitted by [`DrawList`].
pub const DRAW_LIST_SCHEMA_VERSION: u32 = 1;

/// Projection options controlling [`DrawList`] construction from a compact paint scene.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DrawListOptions {
    /// Bake SVG2 endpoint markers into group-local path items and clear [`DrawList::markers`].
    pub expand_markers: bool,
}

/// A complete drawing in diagram coordinates, independent of the source and render session.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(transparent)]
pub struct DrawList(DrawListData);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename = "DrawList", rename_all = "camelCase")]
struct DrawListData {
    #[serde(deserialize_with = "deserialize_schema_version")]
    schema_version: u32,
    family: String,
    viewport: DrawViewport,
    metadata: DrawMetadata,
    markers: Vec<DrawMarker>,
    groups: Vec<DrawGroup>,
    edge_layers: DrawEdgeLayers,
}

/// Axis-aligned rectangle in Y-down diagram coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DrawBox {
    /// Left coordinate.
    pub x: f64,
    /// Top coordinate.
    pub y: f64,
    /// Non-negative width.
    pub width: f64,
    /// Non-negative height.
    pub height: f64,
}

/// RGBA color value. RGB channels are in `0..=255`; alpha is in `0..=1`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DrawColor {
    /// Red channel in `0..=255`.
    pub red: f64,
    /// Green channel in `0..=255`.
    pub green: f64,
    /// Blue channel in `0..=255`.
    pub blue: f64,
    /// Opacity channel in `0..=1`.
    pub alpha: f64,
}

/// Root drawing viewport and optional canvas background color.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawViewport {
    /// Diagram coordinate bounds covered by the drawing.
    pub view_box: DrawBox,
    /// Intrinsic viewport width in diagram units.
    pub width: f64,
    /// Intrinsic viewport height in diagram units.
    pub height: f64,
    /// Paint the view box with this color before painting the groups.
    pub canvas: Option<DrawColor>,
}

/// Accessibility metadata attached to a [`DrawList`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrawMetadata {
    /// Optional accessible title authored on the diagram.
    pub title: Option<String>,
    /// Optional accessible description authored on the diagram.
    pub description: Option<String>,
}

/// Coordinate scaling mode for a [`DrawMarker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DrawMarkerUnits {
    /// Marker coordinates are already in diagram user space.
    UserSpaceOnUse,
    /// Marker coordinates scale with the referencing path's stroke width.
    StrokeWidth,
}

/// Orientation rule for placing a [`DrawMarker`] on a path endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DrawMarkerOrient {
    /// Align with the path tangent at the endpoint.
    Auto,
    /// Align with the path tangent, reversing the orientation at the start endpoint.
    AutoStartReverse,
    /// Rotate by a fixed finite angle in degrees.
    Angle(#[serde(deserialize_with = "deserialize_finite_angle")] f64),
}

fn deserialize_finite_angle<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<f64, D::Error> {
    let degrees = f64::deserialize(deserializer)?;
    finite(degrees).map_err(de::Error::custom)?;
    Ok(degrees)
}

/// Reusable path-endpoint marker definition indexed by [`DrawPath::start_marker`] and [`DrawPath::end_marker`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawMarker {
    /// Optional local view box mapped into `(width, height)`.
    pub view_box: Option<DrawBox>,
    /// Reference point `[x, y]` anchored to the path endpoint.
    pub reference: [f64; 2],
    /// Marker viewport width.
    pub width: f64,
    /// Marker viewport height.
    pub height: f64,
    /// Coordinate scaling convention.
    pub units: DrawMarkerUnits,
    /// Orientation rule along the referencing path.
    pub orient: DrawMarkerOrient,
    /// Use round stroke caps and joins, and allow overflow by default.
    pub round_stroke: bool,
    /// Primary marker contour commands.
    pub commands: Vec<DrawPathCommand>,
    /// Primary fill and stroke paint.
    pub paint: DrawPaint,
    /// Additional sub-paths painted in order for compound markers (for example ER cardinalities).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_parts: Vec<DrawMarkerPart>,
    /// Explicit SVG marker overflow override (`Some(true)` disables clipping to the marker viewport).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overflow_visible: Option<bool>,
}

/// Secondary path and paint entry inside a compound [`DrawMarker`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrawMarkerPart {
    /// Sub-path contour commands in marker coordinates.
    pub commands: Vec<DrawPathCommand>,
    /// Fill and stroke paint for this part.
    pub paint: DrawPaint,
}

/// Semantic role of a [`DrawGroup`] in painter order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DrawRole {
    /// Drop-shadow or depth backdrop layer.
    Depth,
    /// Diagram node, actor, entity, class, or state shape.
    Node,
    /// Connector or relationship path.
    Edge,
    /// Label painted over or beside an edge.
    EdgeLabel,
    /// Subgraph, namespace, frame, or composite container.
    Cluster,
    /// Diagram note box.
    Note,
    /// Sequence activation bar.
    Activation,
    /// Diagram title, caption, or non-node annotation.
    Annotation,
}

/// Ordered group of drawing primitives sharing role, effects, and optional interaction metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrawGroup {
    /// Optional local identity, without an SVG scope or group ordinal.
    pub id: Option<String>,
    /// Semantic role of the items in this group.
    pub role: DrawRole,
    /// Optional transform, opacity, and local clip applied to the group.
    pub effects: Option<DrawGroupEffects>,
    /// Optional inert hyperlink or tooltip metadata for this group.
    pub interaction: Option<DrawInteraction>,
    /// Drawing primitives painted in array order.
    pub items: Vec<DrawItem>,
}

/// Affine transform, group opacity, and pre-transform clip attached to a [`DrawGroup`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DrawGroupEffects {
    /// Optional 2D affine transform applied to the group.
    pub transform: Option<DrawGroupTransform>,
    /// Optional group-level opacity multiplier in `0..=1`.
    pub opacity: Option<f64>,
    /// A clip in the group's local coordinates, before applying its transform.
    pub clip: Option<DrawBox>,
}

/// 2D affine transform represented by column basis vectors and a translation offset.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DrawGroupTransform {
    /// The images of the unit X and Y vectors, in that order.
    pub columns: [[f64; 2]; 2],
    /// Translation vector `[tx, ty]` in diagram coordinates.
    pub translation: [f64; 2],
}

/// Inert navigation metadata from the diagram. Hosts decide what links they allow or open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrawInteraction {
    /// Optional link destination URL.
    pub href: Option<String>,
    /// Optional link target hint (for example `_blank`).
    pub target: Option<String>,
    /// Optional tooltip text.
    pub tooltip: Option<String>,
}

/// Single primitive emitted inside a [`DrawGroup`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DrawItem {
    /// Axis-aligned rectangle with optional uniform corner radius.
    Rect {
        /// Bounding rectangle.
        bounds: DrawBox,
        /// Corner radius (`0.0` for sharp corners).
        radius: f64,
        /// Fill and stroke paint.
        paint: DrawPaint,
    },
    /// Circle defined by center and radius.
    Circle {
        /// Center point `[cx, cy]`.
        center: [f64; 2],
        /// Circle radius.
        radius: f64,
        /// Fill and stroke paint.
        paint: DrawPaint,
    },
    /// Axis-aligned ellipse defined by center and X/Y radii.
    Ellipse {
        /// Center point `[cx, cy]`.
        center: [f64; 2],
        /// Horizontal and vertical radii `[rx, ry]`.
        radii: [f64; 2],
        /// Fill and stroke paint.
        paint: DrawPaint,
    },
    /// Closed polygon defined by ordered vertices.
    Polygon {
        /// Ordered vertex list `[x, y]`.
        points: Vec<[f64; 2]>,
        /// Fill and stroke paint.
        paint: DrawPaint,
    },
    /// Vector path with optional endpoint markers and local clips.
    Path(DrawPath),
    /// Vector path clipped to a frame minus rectangular and circular cutouts.
    WindowedPath {
        /// Underlying edge or shape path.
        path: DrawPath,
        /// Clipping frame and cutout regions.
        window: DrawClipWindow,
    },
    /// Single-run text primitive.
    Text(DrawText),
    /// Multi-run text block sharing anchor, baseline, and typography.
    TextRuns(DrawTextRuns),
}

/// Fill and stroke styling for a vector primitive.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DrawPaint {
    /// Optional fill color.
    pub fill: Option<DrawColor>,
    /// Optional stroke style.
    pub stroke: Option<DrawStroke>,
}

/// Stroke color, width, dash pattern, and join/cap style.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawStroke {
    /// Stroke color.
    pub color: DrawColor,
    /// Stroke width in diagram units.
    pub width: f64,
    /// Optional repeating `[dash, gap]` pattern.
    pub dash: Option<[f64; 2]>,
    /// Stroke endpoint cap style (defaults to [`DrawLineCap::Butt`]).
    #[serde(default, skip_serializing_if = "is_butt")]
    pub line_cap: DrawLineCap,
    /// Stroke corner join style (defaults to [`DrawLineJoin::Miter`]).
    #[serde(default, skip_serializing_if = "is_miter")]
    pub line_join: DrawLineJoin,
}

fn is_butt(cap: &DrawLineCap) -> bool {
    *cap == DrawLineCap::Butt
}

fn is_miter(join: &DrawLineJoin) -> bool {
    *join == DrawLineJoin::Miter
}

/// Vector path contour with paint, optional endpoint markers, and group-local clips.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawPath {
    /// Ordered drawing commands defining the path contour.
    pub commands: Vec<DrawPathCommand>,
    /// Fill and stroke paint.
    pub paint: DrawPaint,
    /// Zero-based index into [`DrawList::markers`] for the path start endpoint.
    pub start_marker: Option<usize>,
    /// Zero-based index into [`DrawList::markers`] for the path end endpoint.
    pub end_marker: Option<usize>,
    /// Intersect these clips in group-local coordinates before applying group effects.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clips: Vec<DrawLocalClip>,
}

/// Group-local clip region attached to a [`DrawPath`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DrawLocalClip {
    /// Axis-aligned rounded rectangle clip in group-local coordinates.
    Rect {
        /// Clip rectangle bounds.
        bounds: DrawBox,
        /// Uniform corner radius (`0.0` for sharp corners).
        radius: f64,
    },
    /// Rectangle clip placed by an affine transform in group-local coordinates.
    TransformedRect {
        /// Clip rectangle bounds in the transform's local coordinates.
        bounds: DrawBox,
        /// Affine transform mapping `bounds` into group-local coordinates.
        transform: DrawGroupTransform,
    },
}

/// Single vector contour command in Y-down diagram or marker coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DrawPathCommand {
    /// Start a new subpath at `end`.
    MoveTo {
        /// Target point `[x, y]`.
        end: [f64; 2],
    },
    /// Straight line segment from the current point to `end`.
    LineTo {
        /// Segment endpoint `[x, y]`.
        end: [f64; 2],
    },
    /// Quadratic Bezier curve from the current point to `end`.
    QuadTo {
        /// Control point `[cx, cy]`.
        control: [f64; 2],
        /// Curve endpoint `[x, y]`.
        end: [f64; 2],
    },
    /// Cubic Bezier curve from the current point to `end`.
    CubicTo {
        /// First control point `[c1x, c1y]`.
        control1: [f64; 2],
        /// Second control point `[c2x, c2y]`.
        control2: [f64; 2],
        /// Curve endpoint `[x, y]`.
        end: [f64; 2],
    },
    /// Elliptical arc with x-axis rotation in degrees, using the SVG endpoint convention.
    ArcTo {
        /// Ellipse radii `[rx, ry]`.
        radii: [f64; 2],
        /// Rotation of the ellipse's x-axis in degrees.
        x_axis_rotation_deg: f64,
        /// Whether to choose the arc sweep greater than 180 degrees.
        large_arc: bool,
        /// Whether the arc sweeps clockwise in Y-down coordinates.
        clockwise: bool,
        /// Arc endpoint `[x, y]`.
        end: [f64; 2],
    },
    /// Close the current subpath back to its initial point.
    Close,
}

/// Keeps the shaft inside the frame and subtracts the union of the cutouts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawClipWindow {
    /// Outer clipping frame containing the path.
    pub frame: DrawClipRect,
    /// Rectangular cutout regions subtracted from the shaft (for example caption boxes).
    pub cutouts: Vec<DrawClipRect>,
    /// Paint endpoint markers without the shaft window when this is true.
    pub separate_markers: bool,
    /// Circular cutout regions subtracted from the shaft (for example hollow ER zero rings).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub circle_cutouts: Vec<DrawClipCircle>,
}

/// Circular region subtracted from a [`DrawClipWindow`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DrawClipCircle {
    /// Circle center `[cx, cy]`.
    pub center: [f64; 2],
    /// Circle radius.
    pub radius: f64,
}

/// Clip contour coordinates, in endpoint form to preserve the emitted edges of the rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DrawClipRect {
    /// Top-left corner `[min_x, min_y]`.
    pub min: [f64; 2],
    /// Bottom-right corner `[max_x, max_y]`.
    pub max: [f64; 2],
}

/// Horizontal text alignment relative to the text anchor point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DrawTextAnchor {
    /// Align the start edge of the text at the anchor x coordinate.
    Start,
    /// Center the text horizontally around the anchor x coordinate.
    Middle,
    /// Align the end edge of the text at the anchor x coordinate.
    End,
}

/// Vertical baseline reference used to position a text primitive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DrawTextBaseline {
    /// Standard alphabetic baseline.
    Alphabetic,
    /// Ideographic/central midline baseline.
    Central,
    /// Halfway baseline matching SVG `dominant-baseline="middle"`.
    Middle,
}

/// Single-run text primitive in diagram coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawText {
    /// UTF-8 text content to shape and paint.
    pub text: String,
    /// Anchor position `[x, y]` before applying `dy`.
    pub position: [f64; 2],
    /// Additional vertical offset added to `position[1]`.
    pub dy: f64,
    /// Horizontal text alignment.
    pub anchor: DrawTextAnchor,
    /// Vertical baseline reference.
    pub baseline: DrawTextBaseline,
    /// Font and fill styling.
    pub style: DrawTextStyle,
    /// Layout reservation for the label, which can be shared by several lines.
    pub reserved_bounds: Option<DrawBox>,
}

/// Multi-run text block sharing alignment, baseline, typography, and optional target length.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawTextRuns {
    /// Positioned text runs painted in order.
    pub runs: Vec<DrawTextRun>,
    /// Shared horizontal alignment.
    pub anchor: DrawTextAnchor,
    /// Shared vertical baseline reference.
    pub baseline: DrawTextBaseline,
    /// Shared font and fill styling.
    pub style: DrawTextStyle,
    /// When present, fit both glyphs and spacing to this length.
    pub text_length: Option<f64>,
    /// Optional layout reservation shared across the runs.
    pub reserved_bounds: Option<DrawBox>,
}

/// One positioned text run inside a [`DrawTextRuns`] block.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrawTextRun {
    /// UTF-8 text content for this run.
    pub text: String,
    /// Anchor position `[x, y]` before applying `dy`.
    pub position: [f64; 2],
    /// Additional vertical offset added to `position[1]`.
    pub dy: f64,
}

/// Typography and fill specification for [`DrawText`] and [`DrawTextRuns`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrawTextStyle {
    /// Ordered fallback font-family stack.
    pub families: Vec<DrawFontFamily>,
    /// Font size in diagram units.
    pub size: f64,
    /// CSS numeric font weight (`100..=900`). An omitted weight uses normal (`400`).
    pub weight: Option<u16>,
    /// Font slant style.
    pub style: DrawFontStyle,
    /// Text fill color.
    pub fill: DrawColor,
}

/// Entry in a [`DrawTextStyle::families`] font stack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "name", rename_all = "camelCase")]
pub enum DrawFontFamily {
    /// Named font family (for example `"Inter"` or `"Fira Code"`).
    Named(String),
    /// Generic CSS font family keyword.
    Generic(DrawGenericFontFamily),
}

/// Generic CSS font family keywords admitted in [`DrawFontFamily::Generic`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DrawGenericFontFamily {
    /// Generic `serif` family.
    Serif,
    /// Generic `sans-serif` family.
    SansSerif,
    /// Generic `monospace` family.
    Monospace,
    /// Generic `cursive` family.
    Cursive,
    /// Generic `fantasy` family.
    Fantasy,
    /// Generic `system-ui` family.
    SystemUi,
}

/// Font slant style for text primitives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DrawFontStyle {
    /// Upright normal style.
    Normal,
    /// True italic style.
    Italic,
    /// Slanted oblique style.
    Oblique,
}

/// Surface-contrast overlay table replayed on top of edge paths that cross container backgrounds.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DrawEdgeLayers {
    /// Reusable surface clips, indexed by layer references. Empty slots are not referenceable.
    pub clips: Vec<Option<DrawSurfaceClip>>,
    /// If not empty, one row per item of each edge group in painter order. Replay a row
    /// immediately after its base path, in order, using each layer's stroke color and markers.
    pub paths: Vec<Vec<DrawEdgeLayer>>,
}

/// Single clipped surface-contrast override entry replayed after an edge's base path.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawEdgeLayer {
    /// Zero-based index into [`DrawEdgeLayers::clips`].
    pub clip: usize,
    /// Replacement stroke color inside the clipped surface.
    pub color: DrawColor,
    /// Optional replacement start marker index into [`DrawList::markers`].
    pub start_marker: Option<usize>,
    /// Optional replacement end marker index into [`DrawList::markers`].
    pub end_marker: Option<usize>,
}

/// Rounded rectangular surface clip referenced by [`DrawEdgeLayer::clip`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DrawSurfaceClip {
    /// Surface bounds in diagram coordinates.
    pub bounds: DrawBox,
    /// Uniform corner radius (`0.0` for sharp corners).
    pub radius: f64,
}

fn deserialize_schema_version<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<u32, D::Error> {
    let version = u32::deserialize(deserializer)?;
    if version != DRAW_LIST_SCHEMA_VERSION {
        return Err(de::Error::custom(format_args!(
            "unsupported DrawList schemaVersion {version}; expected {DRAW_LIST_SCHEMA_VERSION}"
        )));
    }
    Ok(version)
}

impl<'de> Deserialize<'de> for DrawList {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let data = DrawListData::deserialize(deserializer)?;
        data.validate(None).map_err(de::Error::custom)?;
        Ok(Self(data))
    }
}

impl DrawList {
    /// Reloads a JSON drawing after validating its schema, geometry, and resource references.
    ///
    /// # Errors
    ///
    /// Returns an error if the JSON syntax is invalid, `schemaVersion` does not equal
    /// [`DRAW_LIST_SCHEMA_VERSION`], or any geometry, color, or marker/clip reference fails
    /// validation.
    #[cfg(any(test, feature = "draw-list-decode"))]
    pub fn from_json(json: &str) -> Result<Self> {
        Ok(serde_json::from_str(json)?)
    }

    /// Projects a [`PaintScene`] and optional surface-contrast edge layers into a validated
    /// [`DrawList`] using default [`DrawListOptions`].
    ///
    /// # Errors
    ///
    /// Returns an error if projection fails geometry/reference validation or if `meter` reports
    /// cancellation or a resource-limit violation.
    pub fn from_paint_scene(
        family: &str,
        scene: &PaintScene<'_>,
        layers: SceneEdgeLayers<'_>,
        meter: &OperationWorkMeter,
    ) -> Result<Self> {
        Self::from_paint_scene_with_options(
            family,
            scene,
            layers,
            &DrawListOptions::default(),
            meter,
        )
    }

    /// Projects a [`PaintScene`] and optional surface-contrast edge layers into a validated
    /// [`DrawList`] with explicit projection `options`.
    ///
    /// When [`DrawListOptions::expand_markers`] is `true`, endpoint markers and surface-contrast
    /// edge overlays are baked into plain paths via [`DrawList::into_expanded_markers`].
    ///
    /// # Errors
    ///
    /// Returns an error if projection or optional marker expansion fails validation or if `meter`
    /// reports cancellation or a resource-limit violation.
    pub fn from_paint_scene_with_options(
        family: &str,
        scene: &PaintScene<'_>,
        layers: SceneEdgeLayers<'_>,
        options: &DrawListOptions,
        meter: &OperationWorkMeter,
    ) -> Result<Self> {
        meter.checkpoint(OperationPhase::Emit)?;
        let project = Projection {
            meter,
            marker_count: scene.markers.len(),
        };
        let viewport = scene.viewport;
        let mut paths = (!layers.paths.is_empty()).then(|| layers.paths.iter().copied());
        let mut groups = Vec::with_capacity(scene.groups.len());
        let mut edge_paths = Vec::with_capacity(layers.paths.len());
        for_each_paint_group(scene, |group| {
            meter.charge_emit_work(1)?;
            let effects = group.effects.copied().map(effects).transpose()?;
            if group.items.is_empty() {
                return Ok(());
            }
            let id = group
                .interaction
                .map(|interaction| interaction.owner_id)
                .or_else(|| group.id.map(SvgId::semantic_str));
            let mut items = Vec::with_capacity(group.items.len());
            for item in group.items {
                items.push(project.item(*item)?);
                if matches!(group.role, SceneRole::Edge)
                    && let Some(rows) = &mut paths
                {
                    let row = rows
                        .next()
                        .ok_or_else(|| invalid("missing edge layer row"))?;
                    edge_paths.push(project.edge_row(*item, row, layers.clips)?);
                }
            }
            groups.push(DrawGroup {
                id: project.optional_string(id)?,
                role: draw_role(group.role),
                effects,
                interaction: group
                    .interaction
                    .map(|interaction| project.interaction(interaction))
                    .transpose()?,
                items,
            });
            Ok(())
        })?;
        if paths.is_some_and(|mut rows| rows.next().is_some()) {
            return Err(invalid("edge layers refer to absent paths"));
        }
        let draw_list = Self(DrawListData {
            schema_version: DRAW_LIST_SCHEMA_VERSION,
            family: project.string(family)?,
            viewport: DrawViewport {
                view_box: view_box(viewport.view_box)?,
                width: positive_number(viewport.width)?,
                height: positive_number(viewport.height)?,
                canvas: viewport.canvas.map(color).transpose()?,
            },
            metadata: DrawMetadata {
                title: scene
                    .metadata
                    .title
                    .map(|text| project.text(text))
                    .transpose()?,
                description: scene
                    .metadata
                    .description
                    .map(|text| project.text(text))
                    .transpose()?,
            },
            markers: scene
                .markers
                .iter()
                .map(|marker| project.marker(*marker))
                .collect::<Result<_>>()?,
            groups,
            edge_layers: DrawEdgeLayers {
                clips: layers
                    .clips
                    .iter()
                    .map(|clip| project.surface_clip(*clip))
                    .collect::<Result<_>>()?,
                paths: edge_paths,
            },
        });
        meter.checkpoint(OperationPhase::Emit)?;
        if options.expand_markers {
            draw_list.into_expanded_markers(meter)
        } else {
            Ok(draw_list)
        }
    }

    /// Returns the DrawList wire schema version (currently [`DRAW_LIST_SCHEMA_VERSION`]).
    pub const fn schema_version(&self) -> u32 {
        self.0.schema_version
    }

    /// Returns the diagram family identifier (for example `"flowchart"` or `"sequence"`).
    pub fn family(&self) -> &str {
        &self.0.family
    }

    /// Returns the diagram viewport (`viewBox`, intrinsic dimensions, and optional canvas color).
    pub const fn viewport(&self) -> &DrawViewport {
        &self.0.viewport
    }

    /// Returns optional accessibility title and description metadata.
    pub const fn metadata(&self) -> &DrawMetadata {
        &self.0.metadata
    }

    /// Returns the reusable marker definition table referenced by path endpoints and edge overlays.
    pub fn markers(&self) -> &[DrawMarker] {
        &self.0.markers
    }

    /// Returns the top-level paint groups in painter order (back to front).
    pub fn groups(&self) -> &[DrawGroup] {
        &self.0.groups
    }

    /// Returns the surface-contrast edge overlay table aligned with [`DrawRole::Edge`] items.
    pub const fn edge_layers(&self) -> &DrawEdgeLayers {
        &self.0.edge_layers
    }

    /// Encodes compact JSON under the operation's `max_layout_json_bytes` limit.
    ///
    /// # Errors
    ///
    /// Returns an error if serialization fails, the serialized output exceeds the configured byte
    /// budget, or `meter` reports cancellation.
    pub fn to_json_bounded(&self, meter: &OperationWorkMeter) -> Result<String> {
        let bytes = buffer_layout_json(meter, |out| Ok(serde_json::to_writer(out, self)?))?;
        String::from_utf8(bytes).map_err(|_| invalid("JSON serialization produced invalid UTF-8"))
    }

    /// Writes compact JSON to `writer` under the operation's `max_layout_json_bytes` limit.
    ///
    /// Cancellation and byte admission precede publication. Only a writer error can interrupt
    /// publication once it starts. The writer is not flushed.
    ///
    /// # Errors
    ///
    /// Returns an error if serialization fails, the output exceeds the configured byte budget,
    /// `meter` reports cancellation, or writing to `writer` fails.
    pub fn write_draw_list_json(
        &self,
        writer: impl Write,
        meter: &OperationWorkMeter,
    ) -> Result<()> {
        write_bounded_layout_json(writer, meter, |out| Ok(serde_json::to_writer(out, self)?))
    }
}

impl DrawListData {
    fn validate(&self, meter: Option<&OperationWorkMeter>) -> Result<()> {
        validation_checkpoint(meter, 0)?;
        self.viewport.view_box.validate_view_box()?;
        positive_size(self.viewport.width, self.viewport.height)?;
        self.viewport.canvas.map(DrawColor::validate).transpose()?;
        for (index, marker) in self.markers.iter().enumerate() {
            validation_checkpoint(meter, index)?;
            marker
                .view_box
                .map(DrawBox::validate_view_box)
                .transpose()?;
            point(marker.reference)?;
            positive_size(marker.width, marker.height)?;
            if let DrawMarkerOrient::Angle(degrees) = marker.orient {
                finite(degrees)?;
            }
            validate_draw_commands(&marker.commands, meter)?;
            marker.paint.validate()?;
            for part in &marker.extra_parts {
                validate_draw_commands(&part.commands, meter)?;
                part.paint.validate()?;
            }
        }
        for (index, clip) in self.edge_layers.clips.iter().enumerate() {
            validation_checkpoint(meter, index)?;
            if let Some(clip) = clip {
                clip.bounds.validate()?;
                nonnegative(clip.radius)?;
            }
        }

        let mut rows = (!self.edge_layers.paths.is_empty()).then(|| self.edge_layers.paths.iter());
        for (index, group) in self.groups.iter().enumerate() {
            validation_checkpoint(meter, index)?;
            if let Some(effects) = group.effects {
                if let Some(transform) = effects.transform {
                    group_transform_values(SceneGroupTransform {
                        columns: transform.columns,
                        translation: transform.translation,
                    })?;
                }
                effects.opacity.map(validate_group_opacity).transpose()?;
                effects.clip.map(DrawBox::validate).transpose()?;
            }
            for (index, item) in group.items.iter().enumerate() {
                validation_checkpoint(meter, index)?;
                item.validate(self.markers.len(), meter)?;
                if group.role == DrawRole::Edge
                    && let Some(rows) = &mut rows
                {
                    let row = rows
                        .next()
                        .ok_or_else(|| invalid("missing edge layer row"))?;
                    if !row.is_empty() {
                        match item {
                            DrawItem::Path(path) | DrawItem::WindowedPath { path, .. } => {
                                validate_edge_stroke(path.paint.stroke.is_some())?;
                            }
                            _ => return Err(invalid("edge layers require a path")),
                        }
                    }
                    for (index, layer) in row.iter().enumerate() {
                        validation_checkpoint(meter, index)?;
                        validate_clip_index(layer.clip, &self.edge_layers.clips)?;
                        layer.color.validate()?;
                        marker_index(layer.start_marker, self.markers.len())?;
                        marker_index(layer.end_marker, self.markers.len())?;
                    }
                }
            }
        }
        if rows.is_some_and(|mut rows| rows.next().is_some()) {
            return Err(invalid("edge layers refer to absent paths"));
        }
        Ok(())
    }
}

fn validation_checkpoint(meter: Option<&OperationWorkMeter>, index: usize) -> Result<()> {
    if index.is_multiple_of(64)
        && let Some(meter) = meter
    {
        meter.checkpoint(OperationPhase::Emit)?;
    }
    Ok(())
}

impl DrawBox {
    fn validate(self) -> Result<()> {
        validate_box(SceneBox {
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
        })
    }

    fn validate_view_box(self) -> Result<()> {
        positive_size(self.width, self.height)?;
        self.validate()
    }
}

impl DrawColor {
    fn validate(self) -> Result<()> {
        checked_color(SceneColor {
            red: self.red,
            green: self.green,
            blue: self.blue,
            alpha: self.alpha,
        })?;
        Ok(())
    }
}

impl DrawPaint {
    fn validate(self) -> Result<()> {
        self.fill.map(DrawColor::validate).transpose()?;
        if let Some(stroke) = self.stroke {
            stroke.color.validate()?;
            nonnegative(stroke.width)?;
            if let Some(dash) = stroke.dash {
                dash.into_iter().try_for_each(nonnegative)?;
            }
        }
        Ok(())
    }
}

impl DrawItem {
    fn validate(&self, marker_count: usize, meter: Option<&OperationWorkMeter>) -> Result<()> {
        match self {
            Self::Rect {
                bounds,
                radius,
                paint,
            } => {
                bounds.validate()?;
                nonnegative(*radius)?;
                paint.validate()?;
            }
            Self::Circle {
                center,
                radius,
                paint,
            } => {
                point(*center)?;
                positive(*radius)?;
                paint.validate()?;
            }
            Self::Ellipse {
                center,
                radii,
                paint,
            } => {
                point(*center)?;
                positive_size(radii[0], radii[1])?;
                paint.validate()?;
            }
            Self::Polygon { points, paint } => {
                validate_polygon_size(points.len())?;
                for (index, coordinates) in points.iter().enumerate() {
                    validation_checkpoint(meter, index)?;
                    point(*coordinates)?;
                }
                paint.validate()?;
            }
            Self::Path(path) => path.validate(marker_count, meter)?,
            Self::WindowedPath { path, window } => {
                path.validate(marker_count, meter)?;
                validate_clip_rect(window.frame)?;
                for (index, &cutout) in window.cutouts.iter().enumerate() {
                    validation_checkpoint(meter, index)?;
                    validate_clip_rect(cutout)?;
                }
                for (index, cutout) in window.circle_cutouts.iter().enumerate() {
                    validation_checkpoint(meter, index)?;
                    point(cutout.center)?;
                    positive(cutout.radius)?;
                }
            }
            Self::Text(text) => {
                point(text.position)?;
                finite(text.dy)?;
                text.style.validate_geometry()?;
                text.reserved_bounds.map(DrawBox::validate).transpose()?;
            }
            Self::TextRuns(text) => {
                validate_text_run_count(text.runs.len())?;
                for (index, run) in text.runs.iter().enumerate() {
                    validation_checkpoint(meter, index)?;
                    point(run.position)?;
                    finite(run.dy)?;
                }
                text.style.validate_geometry()?;
                text.text_length.map(positive).transpose()?;
                text.reserved_bounds.map(DrawBox::validate).transpose()?;
            }
        }
        Ok(())
    }
}

impl DrawTextStyle {
    fn validate_geometry(&self) -> Result<()> {
        positive(self.size)?;
        validate_font_weight(self.weight)?;
        self.fill.validate()
    }
}

impl DrawPath {
    fn validate(&self, marker_count: usize, meter: Option<&OperationWorkMeter>) -> Result<()> {
        validate_draw_commands(&self.commands, meter)?;
        self.paint.validate()?;
        marker_index(self.start_marker, marker_count)?;
        marker_index(self.end_marker, marker_count)?;
        for (index, clip) in self.clips.iter().enumerate() {
            validation_checkpoint(meter, index)?;
            match *clip {
                DrawLocalClip::Rect { bounds, radius } => {
                    bounds.validate()?;
                    nonnegative(radius)?;
                }
                DrawLocalClip::TransformedRect { bounds, transform } => {
                    bounds.validate()?;
                    group_transform_values(SceneGroupTransform {
                        columns: transform.columns,
                        translation: transform.translation,
                    })?;
                }
            }
        }
        Ok(())
    }
}

fn validate_draw_commands(
    commands: &[DrawPathCommand],
    meter: Option<&OperationWorkMeter>,
) -> Result<()> {
    validate_path_start(matches!(
        commands.first(),
        Some(DrawPathCommand::MoveTo { .. })
    ))?;
    for (index, &command) in commands.iter().enumerate() {
        validation_checkpoint(meter, index)?;
        match command {
            DrawPathCommand::MoveTo { end } | DrawPathCommand::LineTo { end } => {
                point(end)?;
            }
            DrawPathCommand::QuadTo { control, end } => {
                point(control)?;
                point(end)?;
            }
            DrawPathCommand::CubicTo {
                control1,
                control2,
                end,
            } => {
                point(control1)?;
                point(control2)?;
                point(end)?;
            }
            DrawPathCommand::ArcTo {
                radii,
                x_axis_rotation_deg,
                end,
                ..
            } => {
                radii.into_iter().try_for_each(nonnegative)?;
                finite(x_axis_rotation_deg)?;
                point(end)?;
            }
            DrawPathCommand::Close => {}
        }
    }
    Ok(())
}

fn marker_index(index: Option<usize>, marker_count: usize) -> Result<Option<usize>> {
    if index.is_some_and(|index| index >= marker_count) {
        return Err(invalid("path refers to an absent marker"));
    }
    Ok(index)
}

fn validate_clip_index(index: usize, clips: &[Option<impl Sized>]) -> Result<()> {
    if clips.get(index).is_none_or(Option::is_none) {
        return Err(invalid("edge layer refers to an absent surface clip"));
    }
    Ok(())
}

fn validate_clip_rect(rect: DrawClipRect) -> Result<()> {
    point(rect.min)?;
    point(rect.max)?;
    if rect.min[0] >= rect.max[0] || rect.min[1] >= rect.max[1] {
        return Err(invalid("invalid shaft cutout frame"));
    }
    Ok(())
}

fn validate_path_start(starts_with_move: bool) -> Result<()> {
    if !starts_with_move {
        return Err(invalid("path must start with MoveTo"));
    }
    Ok(())
}

fn validate_edge_stroke(has_stroke: bool) -> Result<()> {
    if !has_stroke {
        return Err(invalid("edge layers require a stroke"));
    }
    Ok(())
}

fn validate_polygon_size(count: usize) -> Result<()> {
    if count < 3 {
        return Err(invalid("polygon needs at least three points"));
    }
    Ok(())
}

fn validate_text_run_count(count: usize) -> Result<()> {
    if count == 0 {
        return Err(invalid("missing text runs"));
    }
    Ok(())
}

fn validate_font_weight(weight: Option<u16>) -> Result<()> {
    if weight.is_some_and(|weight| !(1..=1000).contains(&weight)) {
        return Err(invalid("invalid resolved font weight"));
    }
    Ok(())
}

struct Projection<'a> {
    meter: &'a OperationWorkMeter,
    marker_count: usize,
}

impl Projection<'_> {
    fn string(&self, value: &str) -> Result<String> {
        self.meter.charge_emit_work(value.len().div_ceil(64))?;
        Ok(value.to_owned())
    }

    fn optional_string(&self, value: Option<&str>) -> Result<Option<String>> {
        value.map(|value| self.string(value)).transpose()
    }

    fn text(&self, value: &str) -> Result<String> {
        self.meter.charge_emit_work(value.len().div_ceil(64))?;
        if value.is_empty() {
            return Ok(String::new());
        }
        if value.len() <= 1024
            && value
                .as_bytes()
                .iter()
                .all(|&b| (b >= 0x20 || b == b'\t' || b == b'\n') && b != 0xef)
        {
            self.meter.checkpoint(OperationPhase::Emit)?;
            return Ok(value.to_owned());
        }
        let mut text = String::with_capacity(value.len());
        let mut chars = value.chars().peekable();
        let mut index = 0usize;
        while let Some(ch) = chars.next() {
            if index.is_multiple_of(1024) {
                self.meter.checkpoint(OperationPhase::Emit)?;
            }
            index += 1;
            if ch == '\r' {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                text.push('\n');
            } else if is_xml_1_0_char(ch) {
                text.push(ch);
            }
        }
        Ok(text)
    }

    fn interaction(&self, interaction: &SceneInteraction<'_>) -> Result<DrawInteraction> {
        Ok(DrawInteraction {
            href: self.optional_string(interaction.href)?,
            target: self.optional_string(interaction.target)?,
            tooltip: self.optional_string(interaction.tooltip)?,
        })
    }

    fn marker_ref(&self, marker: Option<SceneMarkerRef>) -> Result<Option<usize>> {
        marker_index(marker.map(|SceneMarkerRef(index)| index), self.marker_count)
    }

    fn marker(&self, marker: SceneMarker<'_>) -> Result<DrawMarker> {
        self.meter.charge_emit_work(1)?;
        Ok(DrawMarker {
            view_box: marker.view_box.map(view_box).transpose()?,
            reference: coordinates(marker.reference)?,
            width: positive_number(marker.width)?,
            height: positive_number(marker.height)?,
            units: match marker.units {
                SceneMarkerUnits::UserSpaceOnUse => DrawMarkerUnits::UserSpaceOnUse,
                SceneMarkerUnits::StrokeWidth => DrawMarkerUnits::StrokeWidth,
            },
            orient: match marker.orient {
                SceneMarkerOrient::Auto => DrawMarkerOrient::Auto,
                SceneMarkerOrient::AutoStartReverse => DrawMarkerOrient::AutoStartReverse,
                SceneMarkerOrient::Angle(degrees) => {
                    finite(degrees)?;
                    DrawMarkerOrient::Angle(degrees)
                }
            },
            round_stroke: marker.round_stroke,
            commands: self.commands(marker.commands)?,
            paint: paint(marker.paint)?,
            extra_parts: marker
                .extra_parts
                .iter()
                .map(|part| {
                    self.meter.charge_emit_work(1)?;
                    Ok(DrawMarkerPart {
                        commands: self.commands(part.commands)?,
                        paint: paint(part.paint)?,
                    })
                })
                .collect::<Result<_>>()?,
            overflow_visible: marker.overflow_visible,
        })
    }

    fn commands(&self, commands: &[ScenePathCommand]) -> Result<Vec<DrawPathCommand>> {
        validate_path_start(matches!(
            commands.first(),
            Some(ScenePathCommand::MoveTo(_))
        ))?;
        self.meter.charge_emit_work(commands.len())?;
        let mut out = Vec::with_capacity(commands.len());
        for (index, command) in commands.iter().enumerate() {
            if index.is_multiple_of(64) {
                self.meter.checkpoint(OperationPhase::Emit)?;
            }
            out.push(match *command {
                ScenePathCommand::MoveTo(end) => DrawPathCommand::MoveTo {
                    end: coordinates(end)?,
                },
                ScenePathCommand::LineTo(end) => DrawPathCommand::LineTo {
                    end: coordinates(end)?,
                },
                ScenePathCommand::QuadTo { control, end } => DrawPathCommand::QuadTo {
                    control: coordinates(control)?,
                    end: coordinates(end)?,
                },
                ScenePathCommand::CubicTo {
                    control1,
                    control2,
                    end,
                } => DrawPathCommand::CubicTo {
                    control1: coordinates(control1)?,
                    control2: coordinates(control2)?,
                    end: coordinates(end)?,
                },
                ScenePathCommand::ArcTo {
                    radii,
                    x_axis_rotation_deg,
                    large_arc,
                    clockwise,
                    end,
                } => {
                    radii.into_iter().try_for_each(nonnegative)?;
                    DrawPathCommand::ArcTo {
                        radii: radii.map(canonicalize_number),
                        x_axis_rotation_deg: number(x_axis_rotation_deg)?,
                        large_arc,
                        clockwise,
                        end: coordinates(end)?,
                    }
                }
                ScenePathCommand::Close => DrawPathCommand::Close,
            });
        }
        Ok(out)
    }

    fn path(&self, path: ScenePath<'_>) -> Result<DrawPath> {
        Ok(DrawPath {
            commands: self.commands(path.commands)?,
            paint: paint(path.paint)?,
            start_marker: self.marker_ref(path.start_marker)?,
            end_marker: self.marker_ref(path.end_marker)?,
            clips: Vec::new(),
        })
    }

    fn item(&self, item: SceneItem<'_>) -> Result<DrawItem> {
        self.meter.charge_emit_work(1)?;
        Ok(match item {
            SceneItem::Rect(rect) | SceneItem::ViewportRect { rect, .. } => DrawItem::Rect {
                bounds: bounds(rect.bounds)?,
                radius: length(rect.radius)?,
                paint: paint(rect.paint)?,
            },
            SceneItem::Circle(circle) => DrawItem::Circle {
                center: coordinates(circle.center)?,
                radius: positive_number(circle.radius)?,
                paint: paint(circle.paint)?,
            },
            SceneItem::Ellipse(ellipse) => DrawItem::Ellipse {
                center: coordinates(ellipse.center)?,
                radii: [
                    positive_number(ellipse.radii[0])?,
                    positive_number(ellipse.radii[1])?,
                ],
                paint: paint(ellipse.paint)?,
            },
            SceneItem::Polygon(polygon) => {
                validate_polygon_size(polygon.points.len())?;
                self.meter.charge_emit_work(polygon.points.len())?;
                let [dx, dy] = polygon.offset;
                let points = polygon
                    .points
                    .iter()
                    .enumerate()
                    .map(|(index, &[left, top])| {
                        if index.is_multiple_of(64) {
                            self.meter.checkpoint(OperationPhase::Emit)?;
                        }
                        coordinates([left + dx, top + dy])
                    })
                    .collect::<Result<_>>()?;
                DrawItem::Polygon {
                    points,
                    paint: paint(polygon.paint)?,
                }
            }
            SceneItem::Path(path) | SceneItem::ViewportPath { path, .. } => {
                DrawItem::Path(self.path(path)?)
            }
            SceneItem::WindowedPath { path, window } => DrawItem::WindowedPath {
                path: self.path(path)?,
                window: self.window(window)?,
            },
            SceneItem::Text(text) => DrawItem::Text(self.positioned_text(text)?),
            #[cfg(feature = "lean-text-layout")]
            SceneItem::TextWithFontStack { text, font_family } => DrawItem::Text(
                with_scene_font_stack(text, font_family, self.meter, |text| {
                    self.positioned_text(text)
                })?,
            ),
            SceneItem::TextRuns(text) => {
                validate_text_run_count(text.runs.len())?;
                self.meter.charge_emit_work(text.runs.len())?;
                DrawItem::TextRuns(DrawTextRuns {
                    runs: text
                        .runs
                        .iter()
                        .map(|run| {
                            Ok(DrawTextRun {
                                text: self.text(run.text)?,
                                position: coordinates(run.position)?,
                                dy: number(run.dy)?,
                            })
                        })
                        .collect::<Result<_>>()?,
                    anchor: anchor(text.anchor),
                    baseline: baseline(text.baseline),
                    style: self.style(text.style)?,
                    text_length: text.text_length.map(positive_number).transpose()?,
                    reserved_bounds: text.reserved_bounds.map(bounds).transpose()?,
                })
            }
        })
    }

    fn window(&self, window: SceneClipWindow<'_>) -> Result<DrawClipWindow> {
        let rect = |rect: kurbo::Rect| -> Result<DrawClipRect> {
            Ok(DrawClipRect {
                min: coordinates([rect.x0, rect.y0])?,
                max: coordinates([rect.x1, rect.y1])?,
            })
        };
        rect(window.frame)?;
        let mut frame = window.frame.abs();
        let mut cutouts = Vec::new();
        for &cutout in window.cutouts {
            self.meter.charge_emit_work(1)?;
            let projected = rect(cutout)?;
            if projected.min[0] < projected.max[0] && projected.min[1] < projected.max[1] {
                frame = frame.union(cutout);
                cutouts.push(projected);
            }
        }
        let frame = rect(frame)?;
        validate_clip_rect(frame)?;
        Ok(DrawClipWindow {
            frame,
            cutouts,
            separate_markers: window.separate_markers,
            circle_cutouts: window
                .circle_cutouts
                .iter()
                .map(|circle| {
                    self.meter.charge_emit_work(1)?;
                    Ok(DrawClipCircle {
                        center: coordinates(circle.center)?,
                        radius: positive_number(circle.radius)?,
                    })
                })
                .collect::<Result<_>>()?,
        })
    }

    fn surface_clip(&self, clip: Option<SceneSurfaceClip>) -> Result<Option<DrawSurfaceClip>> {
        self.meter.charge_emit_work(1)?;
        clip.map(|clip| {
            Ok(DrawSurfaceClip {
                bounds: bounds(clip.bounds)?,
                radius: length(clip.radius)?,
            })
        })
        .transpose()
    }

    fn edge_row(
        &self,
        item: SceneItem<'_>,
        row: &[SceneEdgeLayer],
        clips: &[Option<SceneSurfaceClip>],
    ) -> Result<Vec<DrawEdgeLayer>> {
        if !row.is_empty() {
            let path = match item {
                SceneItem::Path(path) => path,
                SceneItem::WindowedPath { path, .. } => path,
                _ => return Err(invalid("edge layers require a path")),
            };
            validate_edge_stroke(path.paint.stroke.is_some())?;
        }
        row.iter()
            .map(|layer| {
                self.meter.charge_emit_work(1)?;
                validate_clip_index(layer.clip, clips)?;
                Ok(DrawEdgeLayer {
                    clip: layer.clip,
                    color: color(layer.color)?,
                    start_marker: self.marker_ref(layer.start_marker)?,
                    end_marker: self.marker_ref(layer.end_marker)?,
                })
            })
            .collect()
    }

    fn style(&self, style: SceneTextStyle<'_>) -> Result<DrawTextStyle> {
        validate_font_families(style.families)?;
        validate_font_weight(style.weight)?;
        self.meter.charge_emit_work(style.families.len())?;
        let mut families = Vec::with_capacity(style.families.len());
        for family in style.families {
            families.push(match family {
                SceneFontFamily::Named(name) => DrawFontFamily::Named(self.string(name)?),
                SceneFontFamily::Generic(family) => DrawFontFamily::Generic(match family {
                    GenericFontFamily::Serif => DrawGenericFontFamily::Serif,
                    GenericFontFamily::SansSerif => DrawGenericFontFamily::SansSerif,
                    GenericFontFamily::Monospace => DrawGenericFontFamily::Monospace,
                    GenericFontFamily::Cursive => DrawGenericFontFamily::Cursive,
                    GenericFontFamily::Fantasy => DrawGenericFontFamily::Fantasy,
                    GenericFontFamily::SystemUi => DrawGenericFontFamily::SystemUi,
                }),
            });
        }
        Ok(DrawTextStyle {
            families,
            size: positive_number(style.size)?,
            weight: style.weight,
            style: match style.style {
                FontStyle::Normal => DrawFontStyle::Normal,
                FontStyle::Italic => DrawFontStyle::Italic,
                FontStyle::Oblique => DrawFontStyle::Oblique,
            },
            fill: color(style.fill)?,
        })
    }

    fn positioned_text(&self, text: SceneText<'_>) -> Result<DrawText> {
        Ok(DrawText {
            text: self.text(text.text)?,
            position: coordinates(text.position)?,
            dy: number(text.dy)?,
            anchor: anchor(text.anchor),
            baseline: baseline(text.baseline),
            style: self.style(text.style)?,
            reserved_bounds: text.reserved_bounds.map(bounds).transpose()?,
        })
    }
}

fn draw_role(role: SceneRole) -> DrawRole {
    match role {
        SceneRole::Depth => DrawRole::Depth,
        SceneRole::Node => DrawRole::Node,
        SceneRole::Edge => DrawRole::Edge,
        SceneRole::EdgeLabel => DrawRole::EdgeLabel,
        SceneRole::Cluster => DrawRole::Cluster,
        SceneRole::Note => DrawRole::Note,
        SceneRole::Activation => DrawRole::Activation,
        SceneRole::Annotation => DrawRole::Annotation,
    }
}

fn anchor(anchor: SceneTextAnchor) -> DrawTextAnchor {
    match anchor {
        SceneTextAnchor::Start => DrawTextAnchor::Start,
        SceneTextAnchor::Middle => DrawTextAnchor::Middle,
        SceneTextAnchor::End => DrawTextAnchor::End,
    }
}

fn baseline(baseline: SceneTextBaseline) -> DrawTextBaseline {
    match baseline {
        SceneTextBaseline::Alphabetic => DrawTextBaseline::Alphabetic,
        SceneTextBaseline::Central => DrawTextBaseline::Central,
        SceneTextBaseline::Middle => DrawTextBaseline::Middle,
    }
}

fn coordinates([left, top]: [f64; 2]) -> Result<[f64; 2]> {
    Ok([number(left)?, number(top)?])
}

fn number(value: f64) -> Result<f64> {
    if value.is_finite() {
        Ok(canonicalize_number(value))
    } else {
        Err(invalid("non-finite coordinate"))
    }
}

fn positive_number(value: f64) -> Result<f64> {
    positive(value)?;
    Ok(canonicalize_number(value))
}

fn length(value: f64) -> Result<f64> {
    nonnegative(value)?;
    Ok(canonicalize_number(value))
}

fn view_box(value: SceneBox) -> Result<DrawBox> {
    Ok(DrawBox {
        width: positive_number(value.width)?,
        height: positive_number(value.height)?,
        ..bounds(value)?
    })
}

fn bounds(value: SceneBox) -> Result<DrawBox> {
    validate_box(value)?;
    Ok(DrawBox {
        x: canonicalize_number(value.x),
        y: canonicalize_number(value.y),
        width: canonicalize_number(value.width),
        height: canonicalize_number(value.height),
    })
}

fn effects(value: SceneGroupEffects) -> Result<DrawGroupEffects> {
    let transform = value
        .transform
        .map(|transform| -> Result<_> {
            let [xx, xy, yx, yy, tx, ty] = group_transform_values(transform)?.map(normalize_zero);
            Ok(DrawGroupTransform {
                columns: [[xx, xy], [yx, yy]],
                translation: [tx, ty],
            })
        })
        .transpose()?;
    let opacity = value
        .opacity
        .map(|opacity| -> Result<_> {
            validate_group_opacity(opacity)?;
            Ok(normalize_zero(opacity))
        })
        .transpose()?;
    let clip = value
        .clip
        .map(|clip| -> Result<_> {
            validate_box(clip)?;
            Ok(DrawBox {
                x: normalize_zero(clip.x),
                y: normalize_zero(clip.y),
                width: normalize_zero(clip.width),
                height: normalize_zero(clip.height),
            })
        })
        .transpose()?;
    Ok(DrawGroupEffects {
        transform,
        opacity,
        clip,
    })
}

fn color(value: SceneColor) -> Result<DrawColor> {
    let value = checked_color(value)?;
    Ok(DrawColor {
        red: canonicalize_number(value.red),
        green: canonicalize_number(value.green),
        blue: canonicalize_number(value.blue),
        alpha: canonicalize_number(value.alpha),
    })
}

fn paint(value: ScenePaint) -> Result<DrawPaint> {
    Ok(DrawPaint {
        fill: value.fill.map(color).transpose()?,
        stroke: value
            .stroke
            .map(|stroke| -> Result<_> {
                Ok(DrawStroke {
                    color: color(stroke.color)?,
                    width: length(stroke.width)?,
                    dash: stroke
                        .dash
                        .map(|[on, off]| -> Result<_> { Ok([length(on)?, length(off)?]) })
                        .transpose()?,
                    line_cap: stroke.line_cap,
                    line_join: stroke.line_join,
                })
            })
            .transpose()?,
    })
}
