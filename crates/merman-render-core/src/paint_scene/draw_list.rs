//! Owned, renderer-neutral projection of an admitted compact paint scene.

use std::io::Write;

use serde::{Deserialize, Deserializer, Serialize, de};

use super::*;
use crate::json_output::{buffer_layout_json, write_bounded_layout_json};

mod expand_markers;

pub use super::{SceneLineCap as DrawLineCap, SceneLineJoin as DrawLineJoin};

pub const DRAW_LIST_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DrawListOptions {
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

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DrawBox {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// RGB channels are in `0..=255`. Alpha is in `0..=1`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DrawColor {
    pub red: f64,
    pub green: f64,
    pub blue: f64,
    pub alpha: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawViewport {
    pub view_box: DrawBox,
    pub width: f64,
    pub height: f64,
    /// Paint the view box with this color before painting the groups.
    pub canvas: Option<DrawColor>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrawMetadata {
    pub title: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DrawMarkerUnits {
    UserSpaceOnUse,
    StrokeWidth,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DrawMarkerOrient {
    Auto,
    AutoStartReverse,
    Angle(#[serde(deserialize_with = "deserialize_finite_angle")] f64),
}

fn deserialize_finite_angle<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<f64, D::Error> {
    let degrees = f64::deserialize(deserializer)?;
    finite(degrees).map_err(de::Error::custom)?;
    Ok(degrees)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawMarker {
    pub view_box: Option<DrawBox>,
    pub reference: [f64; 2],
    pub width: f64,
    pub height: f64,
    pub units: DrawMarkerUnits,
    pub orient: DrawMarkerOrient,
    /// Use round stroke caps and joins, and allow overflow by default.
    pub round_stroke: bool,
    pub commands: Vec<DrawPathCommand>,
    pub paint: DrawPaint,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_parts: Vec<DrawMarkerPart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overflow_visible: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrawMarkerPart {
    pub commands: Vec<DrawPathCommand>,
    pub paint: DrawPaint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DrawRole {
    Depth,
    Node,
    Edge,
    EdgeLabel,
    Cluster,
    Note,
    Activation,
    Annotation,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrawGroup {
    /// Optional local identity, without an SVG scope or group ordinal.
    pub id: Option<String>,
    pub role: DrawRole,
    pub effects: Option<DrawGroupEffects>,
    pub interaction: Option<DrawInteraction>,
    pub items: Vec<DrawItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DrawGroupEffects {
    pub transform: Option<DrawGroupTransform>,
    pub opacity: Option<f64>,
    /// A clip in the group's local coordinates, before applying its transform.
    pub clip: Option<DrawBox>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DrawGroupTransform {
    /// The images of the unit X and Y vectors, in that order.
    pub columns: [[f64; 2]; 2],
    pub translation: [f64; 2],
}

/// Inert navigation metadata from the diagram. Hosts decide what links they allow or open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrawInteraction {
    pub href: Option<String>,
    pub target: Option<String>,
    pub tooltip: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DrawItem {
    Rect {
        bounds: DrawBox,
        radius: f64,
        paint: DrawPaint,
    },
    Circle {
        center: [f64; 2],
        radius: f64,
        paint: DrawPaint,
    },
    Ellipse {
        center: [f64; 2],
        radii: [f64; 2],
        paint: DrawPaint,
    },
    Polygon {
        points: Vec<[f64; 2]>,
        paint: DrawPaint,
    },
    Path(DrawPath),
    WindowedPath {
        path: DrawPath,
        window: DrawClipWindow,
    },
    Text(DrawText),
    TextRuns(DrawTextRuns),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DrawPaint {
    pub fill: Option<DrawColor>,
    pub stroke: Option<DrawStroke>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawStroke {
    pub color: DrawColor,
    pub width: f64,
    pub dash: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "is_butt")]
    pub line_cap: DrawLineCap,
    #[serde(default, skip_serializing_if = "is_miter")]
    pub line_join: DrawLineJoin,
}

fn is_butt(cap: &DrawLineCap) -> bool {
    *cap == DrawLineCap::Butt
}

fn is_miter(join: &DrawLineJoin) -> bool {
    *join == DrawLineJoin::Miter
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawPath {
    pub commands: Vec<DrawPathCommand>,
    pub paint: DrawPaint,
    /// Zero-based indices into the DrawList marker table.
    pub start_marker: Option<usize>,
    pub end_marker: Option<usize>,
    /// Intersect these clips in group-local coordinates before applying group effects.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clips: Vec<DrawLocalClip>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DrawLocalClip {
    Rect {
        bounds: DrawBox,
        radius: f64,
    },
    TransformedRect {
        bounds: DrawBox,
        transform: DrawGroupTransform,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DrawPathCommand {
    MoveTo {
        end: [f64; 2],
    },
    LineTo {
        end: [f64; 2],
    },
    QuadTo {
        control: [f64; 2],
        end: [f64; 2],
    },
    CubicTo {
        control1: [f64; 2],
        control2: [f64; 2],
        end: [f64; 2],
    },
    /// Elliptical arc with x-axis rotation in degrees, using the SVG endpoint convention.
    ArcTo {
        radii: [f64; 2],
        x_axis_rotation_deg: f64,
        large_arc: bool,
        clockwise: bool,
        end: [f64; 2],
    },
    Close,
}

/// Keeps the shaft inside the frame and subtracts the union of the cutouts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawClipWindow {
    pub frame: DrawClipRect,
    pub cutouts: Vec<DrawClipRect>,
    /// Paint endpoint markers without the shaft window when this is true.
    pub separate_markers: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub circle_cutouts: Vec<DrawClipCircle>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DrawClipCircle {
    pub center: [f64; 2],
    pub radius: f64,
}

/// Clip contour coordinates, in endpoint form to preserve the emitted edges of the rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DrawClipRect {
    pub min: [f64; 2],
    pub max: [f64; 2],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DrawTextAnchor {
    Start,
    Middle,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DrawTextBaseline {
    Alphabetic,
    Central,
    Middle,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawText {
    pub text: String,
    pub position: [f64; 2],
    pub dy: f64,
    pub anchor: DrawTextAnchor,
    pub baseline: DrawTextBaseline,
    pub style: DrawTextStyle,
    /// Layout reservation for the label, which can be shared by several lines.
    pub reserved_bounds: Option<DrawBox>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawTextRuns {
    pub runs: Vec<DrawTextRun>,
    pub anchor: DrawTextAnchor,
    pub baseline: DrawTextBaseline,
    pub style: DrawTextStyle,
    /// When present, fit both glyphs and spacing to this length.
    pub text_length: Option<f64>,
    pub reserved_bounds: Option<DrawBox>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrawTextRun {
    pub text: String,
    pub position: [f64; 2],
    pub dy: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrawTextStyle {
    pub families: Vec<DrawFontFamily>,
    pub size: f64,
    /// An omitted weight uses normal (400).
    pub weight: Option<u16>,
    pub style: DrawFontStyle,
    pub fill: DrawColor,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "name", rename_all = "camelCase")]
pub enum DrawFontFamily {
    Named(String),
    Generic(DrawGenericFontFamily),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DrawGenericFontFamily {
    Serif,
    SansSerif,
    Monospace,
    Cursive,
    Fantasy,
    SystemUi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DrawFontStyle {
    Normal,
    Italic,
    Oblique,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DrawEdgeLayers {
    /// Reusable surface clips, indexed by layer references. Empty slots are not referenceable.
    pub clips: Vec<Option<DrawSurfaceClip>>,
    /// If not empty, one row per item of each edge group in painter order. Replay a row
    /// immediately after its base path, in order, using each layer's stroke color and markers.
    pub paths: Vec<Vec<DrawEdgeLayer>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawEdgeLayer {
    pub clip: usize,
    pub color: DrawColor,
    pub start_marker: Option<usize>,
    pub end_marker: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DrawSurfaceClip {
    pub bounds: DrawBox,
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
    pub fn from_json(json: &str) -> Result<Self> {
        Ok(serde_json::from_str(json)?)
    }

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
        let mut groups = Vec::new();
        let mut edge_paths = Vec::new();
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
            let mut items = Vec::new();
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

    pub const fn schema_version(&self) -> u32 {
        self.0.schema_version
    }

    pub fn family(&self) -> &str {
        &self.0.family
    }

    pub const fn viewport(&self) -> &DrawViewport {
        &self.0.viewport
    }

    pub const fn metadata(&self) -> &DrawMetadata {
        &self.0.metadata
    }

    pub fn markers(&self) -> &[DrawMarker] {
        &self.0.markers
    }

    pub fn groups(&self) -> &[DrawGroup] {
        &self.0.groups
    }

    pub const fn edge_layers(&self) -> &DrawEdgeLayers {
        &self.0.edge_layers
    }

    /// Encodes compact JSON under the operation's `max_layout_json_bytes` limit.
    pub fn to_json_bounded(&self, meter: &OperationWorkMeter) -> Result<String> {
        let bytes = buffer_layout_json(meter, |out| Ok(serde_json::to_writer(out, self)?))?;
        String::from_utf8(bytes).map_err(|_| invalid("JSON serialization produced invalid UTF-8"))
    }

    /// Cancellation and byte admission precede publication. Only a writer error can interrupt
    /// publication once it starts. The writer is not flushed.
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
        commands
            .iter()
            .enumerate()
            .map(|(index, command)| {
                if index.is_multiple_of(64) {
                    self.meter.checkpoint(OperationPhase::Emit)?;
                }
                Ok(match *command {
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
                })
            })
            .collect()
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
            #[cfg(feature = "text-layout")]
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
            if cutout.x0 < cutout.x1 && cutout.y0 < cutout.y1 {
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
        FontFamilies::new(style.families)?;
        validate_font_weight(style.weight)?;
        self.meter.charge_emit_work(style.families.len())?;
        let families = style
            .families
            .iter()
            .map(|family| {
                Ok(match family {
                    SceneFontFamily::Named(name) => DrawFontFamily::Named(self.string(name)?),
                    SceneFontFamily::Generic(family) => DrawFontFamily::Generic(match family {
                        GenericFontFamily::Serif => DrawGenericFontFamily::Serif,
                        GenericFontFamily::SansSerif => DrawGenericFontFamily::SansSerif,
                        GenericFontFamily::Monospace => DrawGenericFontFamily::Monospace,
                        GenericFontFamily::Cursive => DrawGenericFontFamily::Cursive,
                        GenericFontFamily::Fantasy => DrawGenericFontFamily::Fantasy,
                        GenericFontFamily::SystemUi => DrawGenericFontFamily::SystemUi,
                    }),
                })
            })
            .collect::<Result<_>>()?;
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
