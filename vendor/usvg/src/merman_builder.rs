// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Bounded construction of a paint tree from resolved Merman geometry.
//!
//! The caller owns admission, text whitespace normalization and operation-level accounting.
//! The scene vocabulary contains no authored styles, URLs or SVG documents.

use std::{fmt, rc::Rc, sync::Arc};

use tiny_skia_path::PathBuilder;

use crate::parser::{ParseBudget, marker};
#[cfg(feature = "text")]
use crate::{
    AlignmentBaseline, DominantBaseline, Font, FontFamily, FontOpticalSizing, FontStyle,
    FontVariation, LengthAdjust, Text, TextAnchor, TextChunk, TextDecoration, TextFlow,
    TextLengthAdjustment, TextSpan, WritingMode, text,
};
use crate::{
    ClipPath, Color, Fill, FillRule, Group, LineCap, LineJoin, Node, NonEmptyString, NonZeroRect,
    Opacity, Options, Paint, PaintOrder, ParseLimits, Path, Rect, Resolvers, Size, Stroke,
    StrokeMiterlimit, StrokeWidth, Transform, Tree, ViewBox,
};

/// Failure to construct a typed paint tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildError {
    /// A supplied coordinate, dimension or style was invalid.
    InvalidGeometry,
    /// A construction ceiling or progress check was reached.
    LimitReached,
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidGeometry => f.write_str("invalid resolved paint geometry or style"),
            Self::LimitReached => f.write_str("resolved paint construction limit reached"),
        }
    }
}

impl std::error::Error for BuildError {}

type Result<T> = std::result::Result<T, BuildError>;

/// The output viewport and its mapping from scene coordinates, using SVG's default meet behavior.
#[derive(Clone, Copy, Debug)]
pub struct Viewport {
    /// Output size in CSS pixels.
    pub size: Size,
    /// Rectangle in scene coordinates.
    pub view_box: NonZeroRect,
    /// Optional canvas paint filling the view box.
    pub canvas: Option<SolidFill>,
}

/// Construction quotas, independent of the font database and image quotas in [`ParseLimits`].
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Maximum number of groups, shapes, text objects, runs and clip definitions.
    pub max_elements: usize,
    /// Maximum cumulative path work, including expanded arcs and marker placement.
    pub max_path_segments: usize,
    /// Maximum total UTF-8 bytes passed to text shaping.
    pub max_text_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_elements: 1_000_000,
            max_path_segments: 2_000_000,
            max_text_bytes: 2_000_000,
        }
    }
}

/// A fill with already resolved color, opacity and winding rule.
#[derive(Clone, Copy, Debug)]
pub struct SolidFill {
    /// Fill color.
    pub color: Color,
    /// Fill opacity.
    pub opacity: Opacity,
    /// Winding rule.
    pub rule: FillRule,
}

impl From<SolidFill> for Fill {
    fn from(fill: SolidFill) -> Self {
        Self {
            paint: Paint::Color(fill.color),
            opacity: fill.opacity,
            rule: fill.rule,
            context_element: None,
        }
    }
}

/// A stroke with already resolved paint and geometry.
#[derive(Clone, Copy, Debug)]
pub struct SolidStroke<'a> {
    /// Stroke color.
    pub color: Color,
    /// Stroke opacity.
    pub opacity: Opacity,
    /// Stroke width.
    pub width: StrokeWidth,
    /// Stroke cap.
    pub cap: LineCap,
    /// Stroke join.
    pub join: LineJoin,
    /// Stroke miter limit.
    pub miter_limit: StrokeMiterlimit,
    /// Nonnegative dash lengths. An empty or all-zero array is a solid stroke.
    pub dashes: &'a [f32],
    /// Dash array offset.
    pub dash_offset: f32,
}

/// Fill and stroke for a geometric primitive.
#[derive(Clone, Copy, Debug, Default)]
pub struct PathPaint<'a> {
    /// Optional solid fill.
    pub fill: Option<SolidFill>,
    /// Optional solid stroke.
    pub stroke: Option<SolidStroke<'a>>,
}

/// Absolute path commands. Arc operands use double precision until cubic conversion.
#[allow(missing_docs)]
#[derive(Clone, Copy, Debug)]
pub enum Command {
    MoveTo([f64; 2]),
    LineTo([f64; 2]),
    QuadTo([f64; 2], [f64; 2]),
    CubicTo([f64; 2], [f64; 2], [f64; 2]),
    ArcTo {
        radii: [f64; 2],
        rotation_degrees: f64,
        large_arc: bool,
        sweep: bool,
        end: [f64; 2],
    },
    Close,
}

/// Resolved vector geometry.
#[allow(missing_docs)]
#[derive(Clone, Copy, Debug)]
pub enum Shape<'a> {
    Rect { bounds: Rect, radii: [f32; 2] },
    Circle { center: [f32; 2], radius: f32 },
    Ellipse { center: [f32; 2], radii: [f32; 2] },
    Polygon(&'a [[f64; 2]]),
    Path(&'a [Command]),
}

/// A group in local coordinates.
#[derive(Clone, Copy, Debug, Default)]
pub struct GroupSpec<'a> {
    /// Resolved group ID. Nonempty IDs must be unique and outside the builder's clip ID prefix.
    pub id: &'a str,
    /// Mapping from local coordinates into the parent group.
    pub transform: Transform,
    /// Group compositing opacity, defaulting to opaque.
    pub opacity: Option<Opacity>,
    /// A rectangular clip in local coordinates.
    pub clip: Option<Rect>,
}

/// SVG endpoint marker orientation.
#[allow(missing_docs)]
#[derive(Clone, Copy, Debug)]
pub enum MarkerOrient {
    Auto,
    AutoStartReverse,
    Angle(f32),
}

/// Paint for one part of a marker.
#[derive(Clone, Copy, Debug)]
pub struct MarkerPart<'a> {
    /// Resolved marker geometry.
    pub shape: Shape<'a>,
    /// Resolved marker paint.
    pub paint: PathPaint<'a>,
}

/// Endpoint marker with no dependencies other than the referencing path's stroke width.
#[derive(Clone, Copy, Debug)]
pub struct Marker<'a> {
    /// Marker viewport size.
    pub size: Size,
    /// Optional marker view box, using the default SVG aspect ratio.
    pub view_box: Option<NonZeroRect>,
    /// Reference point in marker coordinates.
    pub reference: [f32; 2],
    /// Whether marker coordinates scale by the shaft stroke width.
    pub scale_with_stroke: bool,
    /// Marker orientation.
    pub orient: MarkerOrient,
    /// Whether paint may extend beyond the marker viewport.
    pub overflow_visible: bool,
    /// Parts in paint order.
    pub parts: &'a [MarkerPart<'a>],
}

/// A positioned plain text run using the caller's resolved whitespace policy.
#[cfg(feature = "text")]
#[derive(Clone, Copy, Debug)]
pub struct TextRun<'a> {
    /// Text content in logical order. Bidi reordering happens during layout.
    pub text: &'a str,
    /// Absolute run origin in the group.
    pub position: [f32; 2],
    /// Relative baseline offset for the run.
    pub dy: f32,
}

/// A common style for one or more positioned runs in one text object.
#[cfg(feature = "text")]
#[derive(Clone, Copy, Debug)]
pub struct TextStyle<'a> {
    /// Already resolved family list in selection order.
    pub families: &'a [FontFamily],
    /// Font size in scene units.
    pub size: f32,
    /// Authored weight, if present.
    pub weight: Option<u16>,
    /// Authored font style.
    pub style: FontStyle,
    /// Text anchor shared by the runs.
    pub anchor: TextAnchor,
    /// Dominant baseline shared by the runs.
    pub baseline: DominantBaseline,
    /// Alignment baseline shared by the runs.
    pub alignment: AlignmentBaseline,
    /// Text paint.
    pub fill: SolidFill,
    /// Optional target length across the object, using spacing-and-glyphs adjustment.
    pub text_length: Option<f32>,
}

/// Constructs a tree with one bounded visit in paint order.
///
/// `options` and `resolvers` supply rendering defaults and native font resolvers. `parse_limits`
/// carries glyph and embedded font-image expansion ceilings and the operation progress hook.
/// Font-provided glyphs use usvg's existing glyph resource policy.
pub fn build<E: From<BuildError>>(
    viewport: Viewport,
    options: &Options,
    resolvers: &Resolvers<'_>,
    parse_limits: &ParseLimits,
    limits: Limits,
    paint: impl FnOnce(&mut Builder<'_>) -> std::result::Result<(), E>,
) -> std::result::Result<Tree, E> {
    let transform = ViewBox {
        rect: viewport.view_box,
        aspect: Default::default(),
    }
    .to_transform(viewport.size);
    if !transform.is_valid() {
        return Err(BuildError::InvalidGeometry.into());
    }
    #[cfg(feature = "text")]
    let parse_limits = &ParseLimits {
        max_glyph_outline_units: Some(parse_limits.max_glyph_outline_units.unwrap_or(2_000_000)),
        ..parse_limits.clone()
    };
    let mut builder = Builder {
        options,
        #[cfg(feature = "text")]
        resolvers,
        budget: ParseBudget::new(parse_limits),
        remaining: limits,
        exhausted: false,
        group: Group::empty(),
        depth: 0,
        next_clip: 0,
        #[cfg(feature = "text")]
        fonts: text::cache::FontCache::default(),
    };
    #[cfg(not(feature = "text"))]
    let _ = resolvers;
    builder.charge(1, 0, 0)?;
    let visit = |builder: &mut Builder<'_>| {
        if let Some(fill) = viewport.canvas {
            builder.shape(
                Shape::Rect {
                    bounds: viewport.view_box.to_rect(),
                    radii: [0.0; 2],
                },
                PathPaint {
                    fill: Some(fill),
                    stroke: None,
                },
            )?;
        }
        paint(builder)
    };
    if transform.is_identity() {
        visit(&mut builder)?;
    } else {
        builder.group(
            GroupSpec {
                transform,
                ..GroupSpec::default()
            },
            visit,
        )?;
    }
    builder.charge(0, 0, 0)?;
    let mut tree = Tree {
        size: viewport.size,
        root: builder.group,
        linear_gradients: Vec::new(),
        radial_gradients: Vec::new(),
        patterns: Vec::new(),
        clip_paths: Vec::new(),
        masks: Vec::new(),
        filters: Vec::new(),
        #[cfg(feature = "text")]
        fonts: builder.fonts.into_used_fonts(),
    };
    tree.collect_paint_servers();
    tree.root.collect_clip_paths(&mut tree.clip_paths);
    tree.root.collect_masks(&mut tree.masks);
    tree.root.collect_filters(&mut tree.filters);
    if !builder.budget.should_continue() {
        return Err(BuildError::LimitReached.into());
    }
    Ok(tree)
}

/// Scoped writer for resolved paint. Children are emitted in call order.
pub struct Builder<'a> {
    options: &'a Options,
    #[cfg(feature = "text")]
    resolvers: &'a Resolvers<'a>,
    budget: Rc<ParseBudget>,
    remaining: Limits,
    exhausted: bool,
    group: Group,
    depth: u32,
    next_clip: usize,
    #[cfg(feature = "text")]
    fonts: text::cache::FontCache,
}

impl fmt::Debug for Builder<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Builder")
            .field("remaining", &self.remaining)
            .finish_non_exhaustive()
    }
}

impl Builder<'_> {
    fn charge(&mut self, elements: usize, segments: usize, text_bytes: usize) -> Result<()> {
        if self.exhausted
            || !self.budget.should_continue()
            || elements > self.remaining.max_elements
            || segments > self.remaining.max_path_segments
            || text_bytes > self.remaining.max_text_bytes
        {
            self.exhausted = true;
            return Err(BuildError::LimitReached);
        }
        self.remaining.max_elements -= elements;
        self.remaining.max_path_segments -= segments;
        self.remaining.max_text_bytes -= text_bytes;
        Ok(())
    }

    /// Checks whether a caller can translate a borrowed path into builder commands.
    /// The translated commands are charged when emitted, including any arc subdivisions.
    pub fn check_path_input(&mut self, segments: usize) -> Result<()> {
        if segments > self.remaining.max_path_segments {
            self.exhausted = true;
        }
        self.charge(0, 0, 0)
    }

    /// Emits a group with its own transform, opacity and optional rectangular clip.
    pub fn group<E: From<BuildError>>(
        &mut self,
        spec: GroupSpec<'_>,
        paint: impl FnOnce(&mut Self) -> std::result::Result<(), E>,
    ) -> std::result::Result<(), E> {
        self.charge(1, 0, spec.id.len())?;
        // Leave room for the group's children and the referenced clip subroot.
        if self.depth + 1 + u32::from(spec.clip.is_some()) >= self.options.max_depth.min(64) {
            self.exhausted = true;
            return Err(BuildError::LimitReached.into());
        }
        let abs_transform = self.group.abs_transform.pre_concat(spec.transform);
        if !abs_transform.is_valid() || spec.id.starts_with("merman-builder-clip-") {
            return Err(BuildError::InvalidGeometry.into());
        }
        let clip_path = spec.clip.map(|rect| self.rect_clip(rect)).transpose()?;
        let child = Group {
            id: spec.id.to_owned(),
            transform: spec.transform,
            abs_transform,
            opacity: spec.opacity.unwrap_or(Opacity::ONE),
            clip_path,
            ..Group::empty()
        };
        let parent = std::mem::replace(&mut self.group, child);
        self.depth += 1;
        let result = paint(self);
        self.depth -= 1;
        let child = std::mem::replace(&mut self.group, parent);
        result?;
        if child.has_children() {
            self.group.children.push(Node::Group(Box::new(child)));
        } else if child.opacity.get() != 0.0 {
            self.group
                .text_font_omissions
                .merge(&child.text_font_omissions);
        }
        Ok(())
    }

    fn rect_clip(&mut self, rect: Rect) -> Result<Arc<ClipPath>> {
        self.charge(2, 5, 0)?;
        let rect = rect.to_non_zero_rect().ok_or(BuildError::InvalidGeometry)?;
        self.next_clip += 1;
        let id = NonEmptyString::new(format!("merman-builder-clip-{}", self.next_clip)).unwrap();
        let mut clip = ClipPath::empty(id);
        let mut path = Path::new_simple(Arc::new(PathBuilder::from_rect(rect.to_rect())));
        path.fill = Some(Fill::default());
        clip.root.children.push(Node::Path(Box::new(path)));
        Ok(Arc::new(clip))
    }

    /// Emits a shape with its resolved paint.
    pub fn shape(&mut self, shape: Shape<'_>, paint: PathPaint<'_>) -> Result<()> {
        if let Some(path) = self.geometry(shape)? {
            self.push_path(path, paint)?;
        }
        Ok(())
    }

    /// Emits a path, followed by its start and end markers in SVG paint order.
    /// The marker stroke width is separate so a marker-only carrier can use the shaft's width.
    pub fn path(
        &mut self,
        commands: &[Command],
        paint: PathPaint<'_>,
        marker_stroke_width: f32,
        start: Option<Marker<'_>>,
        end: Option<Marker<'_>>,
    ) -> Result<()> {
        let Some(path) = self.geometry(Shape::Path(commands))? else {
            return Ok(());
        };
        self.push_path(Arc::clone(&path), paint)?;
        for (start, marker) in [(true, start), (false, end)] {
            if let Some(marker) = marker {
                self.marker(&path, marker, start, marker_stroke_width)?;
            }
        }
        Ok(())
    }

    fn push_path(&mut self, path: Arc<tiny_skia_path::Path>, paint: PathPaint<'_>) -> Result<()> {
        let fill = paint.fill.map(Fill::from);
        let stroke = paint.stroke.map(|stroke| self.stroke(stroke)).transpose()?;
        let visible = fill.is_some() || stroke.is_some();
        self.group.children.push(Node::Path(Box::new(Path::new(
            Box::default(),
            visible,
            fill,
            stroke,
            PaintOrder::default(),
            self.options.shape_rendering,
            path,
            self.group.abs_transform,
        ))));
        Ok(())
    }

    fn stroke(&mut self, stroke: SolidStroke<'_>) -> Result<Stroke> {
        let len = stroke.dashes.len();
        let expanded_len = len.saturating_mul(1 + len % 2);
        self.charge(0, expanded_len, 0)?;
        let mut sum = 0.0f64;
        for &dash in stroke.dashes {
            if !dash.is_finite() || dash < 0.0 {
                return Err(BuildError::InvalidGeometry);
            }
            sum += f64::from(dash);
        }
        if !stroke.dash_offset.is_finite() || sum > f64::from(f32::MAX) {
            return Err(BuildError::InvalidGeometry);
        }
        let dasharray = (sum > 0.0).then(|| {
            stroke
                .dashes
                .iter()
                .copied()
                .cycle()
                .take(expanded_len)
                .collect()
        });
        Ok(Stroke {
            paint: Paint::Color(stroke.color),
            dasharray,
            dashoffset: stroke.dash_offset,
            miterlimit: stroke.miter_limit,
            opacity: stroke.opacity,
            width: stroke.width,
            linecap: stroke.cap,
            linejoin: stroke.join,
            context_element: None,
        })
    }

    fn marker(
        &mut self,
        path: &tiny_skia_path::Path,
        marker: Marker<'_>,
        start: bool,
        width: f32,
    ) -> Result<()> {
        self.charge(0, path.len(), 0)?;
        let scale = if marker.scale_with_stroke { width } else { 1.0 };
        if scale == 0.0 {
            return Ok(());
        }
        if !scale.is_finite() || scale < 0.0 || !marker.reference.into_iter().all(f32::is_finite) {
            return Err(BuildError::InvalidGeometry);
        }
        let orient = match marker.orient {
            MarkerOrient::Auto => marker::MarkerOrientation::Auto,
            MarkerOrient::AutoStartReverse => marker::MarkerOrientation::AutoStartReverse,
            MarkerOrient::Angle(angle) if angle.is_finite() => {
                marker::MarkerOrientation::Angle(angle)
            }
            MarkerOrient::Angle(_) => return Err(BuildError::InvalidGeometry),
        };
        let view_box = marker.view_box.map_or(Transform::identity(), |rect| {
            ViewBox {
                rect,
                aspect: Default::default(),
            }
            .to_transform(marker.size)
        });
        let Some(transform) =
            marker::endpoint_transform(path, start, orient, view_box, scale, marker.reference)
        else {
            return Ok(());
        };
        let clip = if marker.overflow_visible {
            None
        } else {
            let inverse = view_box.invert().ok_or(BuildError::InvalidGeometry)?;
            let rect = NonZeroRect::from_xywh(0.0, 0.0, marker.size.width(), marker.size.height())
                .ok_or(BuildError::InvalidGeometry)?
                .transform(inverse)
                .ok_or(BuildError::InvalidGeometry)?;
            Some(rect.to_rect())
        };
        self.group(
            GroupSpec {
                transform,
                clip,
                ..GroupSpec::default()
            },
            |builder| {
                for part in marker.parts {
                    builder.shape(part.shape, part.paint)?;
                }
                Ok(())
            },
        )
    }
}

impl Builder<'_> {
    fn geometry(&mut self, shape: Shape<'_>) -> Result<Option<Arc<tiny_skia_path::Path>>> {
        self.charge(1, 0, 0)?;
        match shape {
            Shape::Rect { bounds, radii } => self.rect(bounds, radii),
            Shape::Circle { center, radius } => self.ellipse(center, [radius; 2]),
            Shape::Ellipse { center, radii } => self.ellipse(center, radii),
            Shape::Polygon(points) => {
                let mut path = PathBuilder::new();
                for (index, &point) in points.iter().enumerate() {
                    self.charge(0, 1, 0)?;
                    let [x, y] = point32(point)?;
                    if index == 0 {
                        path.move_to(x, y);
                    } else {
                        path.line_to(x, y);
                    }
                }
                self.charge(0, 1, 0)?;
                path.close();
                Ok(path.finish().map(Arc::new))
            }
            Shape::Path(commands) => self.commands(commands),
        }
    }

    fn rect(&mut self, bounds: Rect, radii: [f32; 2]) -> Result<Option<Arc<tiny_skia_path::Path>>> {
        validate_radii(radii)?;
        let [x, y, w, h] = [bounds.x(), bounds.y(), bounds.width(), bounds.height()];
        if w == 0.0 || h == 0.0 {
            return Ok(None);
        }
        let rx = radii[0].min(w / 2.0);
        let ry = radii[1].min(h / 2.0);
        if rx == 0.0 || ry == 0.0 {
            self.charge(0, 5, 0)?;
            return Ok(Some(Arc::new(PathBuilder::from_rect(bounds))));
        }
        use Command::{Close, LineTo, MoveTo};
        self.commands(&[
            MoveTo(as_f64([x + rx, y])),
            LineTo(as_f64([x + w - rx, y])),
            quarter_arc([rx, ry], [x + w, y + ry]),
            LineTo(as_f64([x + w, y + h - ry])),
            quarter_arc([rx, ry], [x + w - rx, y + h]),
            LineTo(as_f64([x + rx, y + h])),
            quarter_arc([rx, ry], [x, y + h - ry]),
            LineTo(as_f64([x, y + ry])),
            quarter_arc([rx, ry], [x + rx, y]),
            Close,
        ])
    }

    fn ellipse(
        &mut self,
        center: [f32; 2],
        radii: [f32; 2],
    ) -> Result<Option<Arc<tiny_skia_path::Path>>> {
        validate_radii(radii)?;
        let [x, y] = center;
        let [rx, ry] = radii;
        if rx == 0.0 || ry == 0.0 {
            return Ok(None);
        }
        self.commands(&[
            Command::MoveTo(as_f64([x + rx, y])),
            quarter_arc(radii, [x, y + ry]),
            quarter_arc(radii, [x - rx, y]),
            quarter_arc(radii, [x, y - ry]),
            quarter_arc(radii, [x + rx, y]),
            Command::Close,
        ])
    }

    fn commands(&mut self, commands: &[Command]) -> Result<Option<Arc<tiny_skia_path::Path>>> {
        if !matches!(commands.first(), Some(Command::MoveTo(_))) {
            return Err(BuildError::InvalidGeometry);
        }
        let mut path = PathBuilder::new();
        let mut pen = [0.0; 2];
        let mut subpath = pen;
        let mut closed = false;
        for &command in commands {
            self.charge(0, 1, 0)?;
            if closed && !matches!(command, Command::MoveTo(_) | Command::Close) {
                // Match SVG's implicit new subpath following a close command.
                let [x, y] = point32(pen)?;
                path.move_to(x, y);
            }
            closed = matches!(command, Command::Close);
            pen = match command {
                Command::MoveTo(point) => {
                    let [x, y] = point32(point)?;
                    path.move_to(x, y);
                    subpath = point;
                    point
                }
                Command::LineTo(point) => {
                    let [x, y] = point32(point)?;
                    path.line_to(x, y);
                    point
                }
                Command::QuadTo(control, end) => {
                    let [x1, y1] = point32(control)?;
                    let [x, y] = point32(end)?;
                    path.quad_to(x1, y1, x, y);
                    end
                }
                Command::CubicTo(control1, control2, end) => {
                    let [x1, y1] = point32(control1)?;
                    let [x2, y2] = point32(control2)?;
                    let [x, y] = point32(end)?;
                    path.cubic_to(x1, y1, x2, y2, x, y);
                    end
                }
                Command::ArcTo {
                    radii,
                    rotation_degrees,
                    large_arc,
                    sweep,
                    end,
                } => {
                    validate_radii(point32(radii)?)?;
                    let rotation = rotation_degrees.to_radians();
                    if !rotation.is_finite() {
                        return Err(BuildError::InvalidGeometry);
                    }
                    let [x, y] = point32(end)?;
                    let svg_arc = kurbo::SvgArc {
                        from: kurbo::Point::new(pen[0], pen[1]),
                        to: kurbo::Point::new(end[0], end[1]),
                        radii: kurbo::Vec2::new(radii[0], radii[1]),
                        x_rotation: rotation,
                        large_arc,
                        sweep,
                    };
                    if let Some(arc) = kurbo::Arc::from_svg_arc(&svg_arc) {
                        // Charge each cubic before giving it to tiny-skia, even for huge radii.
                        for segment in arc.append_iter(0.1) {
                            let kurbo::PathEl::CurveTo(p1, p2, p) = segment else {
                                unreachable!()
                            };
                            self.charge(0, 1, 0)?;
                            let [x1, y1] = point32([p1.x, p1.y])?;
                            let [x2, y2] = point32([p2.x, p2.y])?;
                            let [x, y] = point32([p.x, p.y])?;
                            path.cubic_to(x1, y1, x2, y2, x, y);
                        }
                    } else {
                        path.line_to(x, y);
                    }
                    end
                }
                Command::Close => {
                    path.close();
                    subpath
                }
            };
        }
        Ok(path.finish().map(Arc::new))
    }
}

fn as_f64(point: [f32; 2]) -> [f64; 2] {
    point.map(f64::from)
}

fn point32(point: [f64; 2]) -> Result<[f32; 2]> {
    let point = point.map(|value| value as f32);
    point
        .into_iter()
        .all(f32::is_finite)
        .then_some(point)
        .ok_or(BuildError::InvalidGeometry)
}

fn validate_radii(radii: [f32; 2]) -> Result<()> {
    radii
        .into_iter()
        .all(|r| r.is_finite() && r >= 0.0)
        .then_some(())
        .ok_or(BuildError::InvalidGeometry)
}

fn quarter_arc(radii: [f32; 2], end: [f32; 2]) -> Command {
    Command::ArcTo {
        radii: as_f64(radii),
        rotation_degrees: 0.0,
        large_arc: false,
        sweep: true,
        end: as_f64(end),
    }
}

#[cfg(feature = "text")]
impl Builder<'_> {
    /// Shapes positioned runs and retains both selectable text and flattened paint.
    pub fn text<'a>(
        &mut self,
        style: TextStyle<'_>,
        runs: impl IntoIterator<Item = TextRun<'a>>,
    ) -> Result<()> {
        self.charge(1, 0, 0)?;
        let font_size =
            strict_num::NonZeroPositiveF32::new(style.size).ok_or(BuildError::InvalidGeometry)?;
        if style
            .weight
            .is_some_and(|weight| !(1..=1000).contains(&weight))
            || style
                .text_length
                .is_some_and(|length| !length.is_finite() || length <= 0.0)
            || style.families.len() > 32
        {
            return Err(BuildError::InvalidGeometry);
        }
        for family in style.families {
            if let FontFamily::Named(name) = family {
                self.charge(0, 0, name.len())?;
            }
        }
        let (ital, slnt) = match style.style {
            FontStyle::Normal => (0.0, 0.0),
            FontStyle::Italic => (1.0, 0.0),
            FontStyle::Oblique => (0.0, -12.0),
        };
        let span = TextSpan {
            start: 0,
            end: 0,
            fill: Some(style.fill.into()),
            stroke: None,
            paint_order: PaintOrder::default(),
            font: Font {
                families: if style.families.is_empty() {
                    vec![FontFamily::Named(self.options.font_family.clone())]
                } else {
                    style.families.to_vec()
                },
                language: self
                    .resolvers
                    .font
                    .default_language()
                    .filter(|tag| text::is_language_tag(tag))
                    .map(str::to_ascii_lowercase),
                style: Some(style.style),
                stretch: None,
                weight: style.weight,
                variations: vec![
                    FontVariation::new(*b"wght", f32::from(style.weight.unwrap_or(400))),
                    FontVariation::new(*b"ital", ital),
                    FontVariation::new(*b"slnt", slnt),
                ],
                explicit_axis_count: 0,
            },
            language: None,
            font_size,
            small_caps: false,
            apply_kerning: true,
            font_features: Vec::new(),
            font_optical_sizing: FontOpticalSizing::Auto,
            decoration: TextDecoration {
                underline: None,
                overline: None,
                line_through: None,
            },
            dominant_baseline: style.baseline,
            alignment_baseline: style.alignment,
            baseline_shift: Vec::new(),
            visible: true,
            letter_spacing: 0.0,
            word_spacing: 0.0,
            text_length: None,
            length_adjust: LengthAdjust::default(),
        };
        let mut chunks = Vec::new();
        let mut dy = Vec::new();
        let mut bytes = 0;
        for run in runs {
            self.charge(1, 0, run.text.len())?;
            let [x, y] = run.position;
            if ![x, y, run.dy].into_iter().all(f32::is_finite) {
                return Err(BuildError::InvalidGeometry);
            }
            if run.text.is_empty() {
                continue;
            }
            // Each positioned tspan starts a chunk, but dy is indexed over the whole text node.
            let count = run.text.chars().count();
            dy.push(run.dy);
            dy.resize(dy.len() + count - 1, 0.0);
            bytes += run.text.len();
            let mut span = span.clone();
            span.end = run.text.len();
            chunks.push(TextChunk {
                x: Some(x),
                y: Some(y),
                anchor: style.anchor,
                right_to_left: false,
                spans: vec![span],
                text_flow: TextFlow::Linear,
                text: run.text.to_owned(),
            });
        }
        if chunks.is_empty() {
            return Ok(());
        }
        let dummy = Rect::from_xywh(0.0, 0.0, 0.0, 0.0).unwrap();
        let length_adjustments = style
            .text_length
            .into_iter()
            .map(|length| TextLengthAdjustment {
                bytes: 0..bytes,
                length,
                mode: LengthAdjust::SpacingAndGlyphs,
                at_text_root: true,
            })
            .collect();
        let mut node = Text {
            id: String::new(),
            rendering_mode: self.options.text_rendering,
            dx: vec![0.0; dy.len()],
            rotate: vec![0.0; dy.len()],
            dy,
            writing_mode: WritingMode::LeftToRight,
            right_to_left: false,
            chunks,
            length_adjustments,
            abs_transform: self.group.abs_transform,
            bounding_box: dummy,
            abs_bounding_box: dummy,
            stroke_bounding_box: dummy,
            abs_stroke_bounding_box: dummy,
            flattened: Box::new(Group::empty()),
            layouted: Vec::new(),
        };
        let omissions = &mut self.group.text_font_omissions;
        if text::convert(
            &mut node,
            self.resolvers.font,
            self.options,
            self.resolvers,
            &self.budget,
            &mut self.exhausted,
            &mut self.fonts,
            false,
            omissions,
        )
        .is_some()
        {
            self.group.children.push(Node::Text(Box::new(node)));
        } else {
            for span in node.layouted.iter().filter(|span| span.has_visible_paint()) {
                for glyph in &span.positioned_glyphs {
                    if glyph.id.0 == 0 {
                        omissions.dropped_notdef = true;
                        omissions.samples_mut().record_characters(&glyph.text);
                    }
                }
            }
        }
        self.charge(0, 0, 0)
    }
}
