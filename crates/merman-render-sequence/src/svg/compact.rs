use std::{borrow::Cow, ops::Range, sync::Arc};

use merman_model::{
    OperationPhase,
    families::sequence::{
        SequenceCentralDecoration, SequenceMessage, SequenceMessageKind, SequenceMessageMarker,
        SequenceMessageStroke,
    },
    presentation::PresentationConfig,
};
use merman_render_core::{
    Bounds, Error, LayoutEdge, LayoutNode,
    config::ResolvedRootConfig,
    entities::decode_mermaid_entities_for_render_text,
    math::{NativeMathFallbackPolicy, PreparedMathLabel, contains_delimited_math},
    mermaid_style::resolve_explicit_css_absolute_font_size_px,
    number_format::canonicalize_number,
    paint_scene::{
        PaintScene, SceneBox, SceneCircle, SceneColor, SceneEdgeLayers, SceneFontFamily,
        SceneGroup, SceneItem, SceneMarker, SceneMarkerOrient, SceneMarkerRef, SceneMarkerUnits,
        SceneMetadata, ScenePaint, ScenePath, ScenePathCommand, SceneRect, SceneRole, SceneStroke,
        SceneText, SceneTextAnchor, SceneTextBaseline, SceneTextStyle, SceneViewport,
    },
    resources::{OperationWorkError, OperationWorkMeter, PreparedTextRetainedReservation},
    root_svg::RootViewportSpec,
    svg_css::SvgId,
    text::{
        FontStyle, ParsedCssFontStack, TextMeasurer, TextStyle,
        line_break::split_mermaid_common_br_lines, parse_css_font_stack,
    },
    theme_svg::elevation::HardShadows,
};
use merman_theme_contract::v2::{Color, Elevation, MarkerStyle, Paint, Texture};
use rustc_hash::FxHashMap;

use super::{
    SequenceEmitCheckpoints, SequenceSvgRequest, actor_effect,
    arrowhead::{ARROWHEAD_REFERENCE, ARROWHEAD_SIZE, sequence_arrowhead},
    css,
    geometry::{
        actor_label_dy, lifeline_endpoints, message_label_x, node_left_top, note_label_position,
    },
    messages::{
        SequenceMessagePaintPlan, SequenceNumbering, format_sequence_number, self_message_points,
        sequence_number_font_size,
    },
    root::sequence_root_bounds,
    settings::SequenceRenderSettings,
};
use crate::preparation::{
    SequenceDrawnTextNode, SequenceMathOccurrence, SequencePreparedArtifact,
    SequenceTerminalTextStyle, SequenceTextSurface, measure_sequence_drawn_line_height,
    prepare_sequence_text_line, sequence_drawn_text_style, sequence_drawn_text_y,
};
use crate::rect_paint::include_rect_stroke_bounds;

mod frames;

const MAX_OPAQUE_TOKEN_BYTES: usize = 8 * 1024;

#[derive(Debug)]
pub enum SequenceCompactError {
    Unsupported(&'static str),
    Render(Error),
}

#[derive(Clone, Copy)]
pub struct SequenceCompactPolicy<'a> {
    pub canvas: Option<&'a Paint>,
    pub textures: &'a [Texture],
    pub allows_trusted_theme_css: bool,
    pub math_fallback: NativeMathFallbackPolicy,
}

impl From<Error> for SequenceCompactError {
    fn from(error: Error) -> Self {
        Self::Render(error)
    }
}

impl From<OperationWorkError> for SequenceCompactError {
    fn from(error: OperationWorkError) -> Self {
        Self::Render(error.into())
    }
}

type Result<T> = std::result::Result<T, SequenceCompactError>;

fn invalid(message: &'static str) -> SequenceCompactError {
    Error::InvalidModel {
        message: message.to_owned(),
    }
    .into()
}

fn unsupported(meter: &OperationWorkMeter, reason: &'static str) -> SequenceCompactError {
    meter
        .checkpoint(OperationPhase::Emit)
        .err()
        .map_or(SequenceCompactError::Unsupported(reason), Into::into)
}

fn admit_token(raw: &str, meter: &OperationWorkMeter) -> Result<()> {
    if raw.len() > MAX_OPAQUE_TOKEN_BYTES {
        return Err(unsupported(meter, "projection-token-bytes"));
    }
    meter.charge_emit_work(1 + raw.len().div_ceil(32))?;
    Ok(())
}

fn has_authored_css(raw: &str, meter: &OperationWorkMeter) -> Result<bool> {
    meter.charge_emit_work(raw.len().div_ceil(64))?;
    let mut start = None;
    let mut end = 0;
    let mut next_check = 64;
    for (index, character) in raw.char_indices() {
        if index >= next_check {
            meter.checkpoint(OperationPhase::Emit)?;
            next_check = index.saturating_add(64);
        }
        if !character.is_whitespace() {
            start.get_or_insert(index);
            end = index + character.len_utf8();
        }
    }
    meter.checkpoint(OperationPhase::Emit)?;
    Ok(start.is_some_and(|start| &raw[start..end] != "{ /* ERROR: Unbalanced CSS */ }"))
}

#[derive(Clone, Copy)]
enum TextRole {
    Actor = 0,
    Message = 1,
    Note = 2,
    ControlKeyword = 3,
    ControlTitle = 4,
    DiagramTitle = 5,
    SequenceNumber = 6,
}

impl TextRole {
    const COUNT: usize = Self::SequenceNumber as usize + 1;
}

struct TerminalFont {
    stack: ParsedCssFontStack,
    fill: SceneColor,
    size: f64,
    weight: u16,
    style: FontStyle,
}

impl TerminalFont {
    fn resolve(
        terminal: SequenceTerminalTextStyle<'_>,
        meter: &OperationWorkMeter,
    ) -> Result<Self> {
        let style = terminal.text_style;
        let family = style
            .font_family
            .as_deref()
            .ok_or_else(|| unsupported(meter, "font-family"))?;
        admit_token(family, meter)?;
        let stack =
            parse_css_font_stack(family).ok_or_else(|| unsupported(meter, "font-family"))?;
        meter.checkpoint(OperationPhase::Emit)?;
        for value in [style.font_weight.as_deref(), style.font_style.as_deref()]
            .into_iter()
            .flatten()
        {
            admit_token(value, meter)?;
        }
        let weight = match style.font_weight.as_deref().map(str::trim) {
            None | Some("normal") => 400,
            Some("bold") => 700,
            Some(raw) => raw
                .parse::<u16>()
                .ok()
                .filter(|weight| (1..=1000).contains(weight))
                .ok_or_else(|| unsupported(meter, "font-weight"))?,
        };
        let font_style = match style.font_style.as_deref().map(str::trim) {
            None | Some("normal") => FontStyle::Normal,
            Some("italic") => FontStyle::Italic,
            Some("oblique") => FontStyle::Oblique,
            _ => return Err(unsupported(meter, "font-style")),
        };
        Ok(Self {
            stack,
            fill: resolved_color(terminal.foreground, meter)?,
            size: style.font_size,
            weight,
            style: font_style,
        })
    }

    fn families(&self) -> Vec<SceneFontFamily<'_>> {
        self.stack
            .resolved_families()
            .map(|(name, generic)| {
                generic.map_or(SceneFontFamily::Named(name), SceneFontFamily::Generic)
            })
            .collect()
    }

    fn scene_style<'a>(&self, families: &'a [SceneFontFamily<'a>]) -> SceneTextStyle<'a> {
        SceneTextStyle {
            families,
            fill: self.fill,
            size: self.size,
            weight: Some(self.weight),
            style: self.style,
        }
    }
}

struct Label<'a> {
    text: Cow<'a, str>,
    _retained: Option<PreparedTextRetainedReservation>,
}

impl<'a> Label<'a> {
    fn decoded(raw: &'a str, meter: &Arc<OperationWorkMeter>) -> Result<Self> {
        Self::prepare(raw, meter, prepare_sequence_text_line)
    }

    fn prepare(
        raw: &'a str,
        meter: &Arc<OperationWorkMeter>,
        decode: impl FnOnce(&'a str) -> Cow<'a, str>,
    ) -> Result<Self> {
        admit_token(raw, meter)?;
        Self::retain(decode(raw), meter)
    }

    fn retain(text: Cow<'a, str>, meter: &Arc<OperationWorkMeter>) -> Result<Self> {
        meter.checkpoint(OperationPhase::Emit)?;
        let retained = match &text {
            Cow::Borrowed(_) => None,
            Cow::Owned(text) => {
                let reservation = meter
                    .reserve_prepared_text_retained_bytes(text.capacity())
                    .map_err(|error| {
                        meter.terminate_absolute_resource_error(error, OperationPhase::Emit)
                    })?;
                Some(reservation)
            }
        };
        Ok(Self {
            text,
            _retained: retained,
        })
    }
}

enum Item<'a> {
    Rect(SceneRect),
    Circle(SceneCircle),
    Line {
        points: [ScenePathCommand; 2],
        stroke: SceneStroke,
        start: Option<SceneMarkerRef>,
        end: Option<SceneMarkerRef>,
    },
    StoredPath {
        commands: Range<usize>,
        paint: ScenePaint,
        markers: [Option<SceneMarkerRef>; 2],
    },
    Math {
        item: SceneItem<'a>,
        commands: Range<usize>,
        role: TextRole,
    },
    Text {
        label: Label<'a>,
        role: TextRole,
        position: [f64; 2],
        dy: f64,
        anchor: SceneTextAnchor,
        baseline: SceneTextBaseline,
        reserved_bounds: Option<SceneBox>,
    },
}

impl Item<'_> {
    fn view<'a>(
        &'a self,
        styles: &[Option<SceneTextStyle<'a>>; TextRole::COUNT],
        path_commands: &'a [ScenePathCommand],
    ) -> Result<SceneItem<'a>> {
        Ok(match self {
            Self::Rect(rect) => SceneItem::Rect(*rect),
            Self::Circle(circle) => SceneItem::Circle(*circle),
            Self::Line {
                points,
                stroke,
                start,
                end,
            } => SceneItem::Path(ScenePath {
                commands: points,
                paint: ScenePaint {
                    stroke: Some(*stroke),
                    fill: None,
                },
                start_marker: *start,
                end_marker: *end,
            }),
            Self::StoredPath {
                commands,
                paint,
                markers: [start, end],
            } => SceneItem::Path(ScenePath {
                commands: path_commands
                    .get(commands.clone())
                    .ok_or_else(|| invalid("Sequence compact stored path lacks commands"))?,
                paint: *paint,
                start_marker: *start,
                end_marker: *end,
            }),
            Self::Math {
                item,
                commands,
                role,
            } => match *item {
                SceneItem::Text(text) => {
                    let base = styles[*role as usize]
                        .ok_or_else(|| invalid("Sequence compact math lacks a resolved font"))?;
                    SceneItem::Text(SceneText {
                        style: SceneTextStyle {
                            families: base.families,
                            ..text.style
                        },
                        ..text
                    })
                }
                item => item.with_path_commands(
                    path_commands
                        .get(commands.clone())
                        .ok_or_else(|| invalid("Sequence compact math path lacks commands"))?,
                ),
            },
            Self::Text {
                label,
                role,
                position,
                dy,
                anchor,
                baseline,
                reserved_bounds,
            } => {
                let mut style = styles[*role as usize]
                    .ok_or_else(|| invalid("Sequence compact text lacks a resolved style"))?;
                if matches!(role, TextRole::SequenceNumber) {
                    style.size = f64::from(sequence_number_font_size(label.text.len()));
                }
                SceneItem::Text(SceneText {
                    text: &label.text,
                    position: *position,
                    dy: *dy,
                    anchor: *anchor,
                    baseline: *baseline,
                    reserved_bounds: *reserved_bounds,
                    style,
                })
            }
        })
    }
}

struct Projected<'a> {
    meter: &'a Arc<OperationWorkMeter>,
    items: Vec<Item<'a>>,
    groups: Vec<(SceneRole, Range<usize>)>,
    uses_arrow: bool,
    path_commands: Vec<ScenePathCommand>,
    math_fallback: NativeMathFallbackPolicy,
}

#[derive(Clone, Copy)]
struct MathPlacement {
    center_x: f64,
    y: f64,
    vertical_anchor: f64,
    reserved_bounds: Option<SceneBox>,
}

impl<'a> Projected<'a> {
    fn math_label(
        &mut self,
        raw: &str,
        prepared: Option<&'a PreparedMathLabel>,
        placement: MathPlacement,
        (role, style): (TextRole, SceneTextStyle<'static>),
    ) -> Result<bool> {
        if let Some(prepared) = prepared.filter(|prepared| prepared.has_compact_parts()) {
            let metrics = prepared.metrics();
            let origin = [
                placement.center_x - metrics.width / 2.0,
                placement.y - placement.vertical_anchor * metrics.height,
            ];
            let bounds = placement.reserved_bounds.unwrap_or(SceneBox {
                x: origin[0],
                y: origin[1],
                width: metrics.width,
                height: metrics.height,
            });
            for (item, commands) in prepared.compact_scene(
                origin,
                (style, bounds),
                self.math_fallback,
                &mut self.path_commands,
                self.meter,
            )? {
                self.item(Item::Math {
                    item,
                    commands,
                    role,
                })?;
            }
            return Ok(true);
        }
        if !contains_delimited_math(raw) {
            return Ok(false);
        }
        let source = self.math_fallback.unavailable_source(raw, self.meter)?;
        let lines = hard_breaks(&source, self.meter)?;
        let top = placement
            .reserved_bounds
            .map_or(placement.y, |bounds| bounds.y);
        for (index, line) in lines.into_iter().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            self.meter.charge_emit_work(1 + line.len().div_ceil(32))?;
            self.item(Item::Text {
                label: Label::retain(
                    Cow::Owned(prepare_sequence_text_line(line).into_owned()),
                    self.meter,
                )?,
                role,
                position: [
                    placement.center_x,
                    top + style.size + index as f64 * style.size,
                ],
                dy: 0.0,
                anchor: SceneTextAnchor::Middle,
                baseline: SceneTextBaseline::Alphabetic,
                reserved_bounds: placement.reserved_bounds,
            })?;
        }
        Ok(true)
    }
    fn reserve_item(&mut self) -> Result<()> {
        self.meter.charge_emit_work(1)?;
        self.items
            .try_reserve(1)
            .map_err(|_| invalid("unable to allocate Sequence compact items"))
    }

    fn item(&mut self, item: Item<'a>) -> Result<()> {
        self.reserve_item()?;
        self.items.push(item);
        Ok(())
    }

    fn group(&mut self, role: SceneRole, start: usize) -> Result<()> {
        if start < self.items.len() {
            self.meter.charge_emit_work(1)?;
            self.groups
                .try_reserve(1)
                .map_err(|_| invalid("unable to allocate Sequence compact groups"))?;
            self.groups.push((role, start..self.items.len()));
        }
        Ok(())
    }

    fn line(
        &mut self,
        from: [f64; 2],
        to: [f64; 2],
        stroke: SceneStroke,
        [start, end]: [Option<SceneMarkerRef>; 2],
    ) -> Result<()> {
        self.uses_arrow |= start.is_some() || end.is_some();
        self.item(Item::Line {
            points: [ScenePathCommand::MoveTo(from), ScenePathCommand::LineTo(to)],
            stroke,
            start,
            end,
        })
    }

    fn path(
        &mut self,
        commands: &[ScenePathCommand],
        paint: ScenePaint,
        markers: [Option<SceneMarkerRef>; 2],
    ) -> Result<()> {
        self.meter.charge_emit_work(1)?;
        self.path_commands
            .try_reserve(commands.len())
            .map_err(|_| invalid("unable to allocate Sequence compact path commands"))?;
        let first = self.path_commands.len();
        self.path_commands.extend_from_slice(commands);
        self.uses_arrow |= markers.iter().any(Option::is_some);
        self.item(Item::StoredPath {
            commands: first..self.path_commands.len(),
            paint,
            markers,
        })
    }

    fn keyword_box(
        &mut self,
        [start, first, second, third, end]: [[f64; 2]; 5],
        paint: ScenePaint,
    ) -> Result<()> {
        self.path(
            &[
                ScenePathCommand::MoveTo(start),
                ScenePathCommand::LineTo(first),
                ScenePathCommand::LineTo(second),
                ScenePathCommand::LineTo(third),
                ScenePathCommand::LineTo(end),
                ScenePathCommand::Close,
            ],
            paint,
            [None, None],
        )
    }

    fn views<'view>(
        &'view self,
        styles: &[Option<SceneTextStyle<'view>>; TextRole::COUNT],
    ) -> Result<Vec<SceneItem<'view>>> {
        self.meter.charge_emit_work(self.items.len())?;
        let mut views = Vec::new();
        views
            .try_reserve_exact(self.items.len())
            .map_err(|_| invalid("unable to allocate Sequence compact item views"))?;
        let checks = SequenceEmitCheckpoints::for_emit(self.meter);
        for (index, item) in self.items.iter().enumerate() {
            checks.checkpoint_loop(index)?;
            views.push(item.view(styles, &self.path_commands)?);
        }
        Ok(views)
    }

    fn groups<'view>(&self, items: &'view [SceneItem<'view>]) -> Result<Vec<SceneGroup<'view>>> {
        self.meter.charge_emit_work(self.groups.len())?;
        let mut groups = Vec::new();
        groups
            .try_reserve_exact(self.groups.len())
            .map_err(|_| invalid("unable to allocate Sequence compact group views"))?;
        let checks = SequenceEmitCheckpoints::for_emit(self.meter);
        for (index, (role, range)) in self.groups.iter().enumerate() {
            checks.checkpoint_loop(index)?;
            groups.push(SceneGroup {
                id: None,
                role: *role,
                effects: None,
                interaction: None,
                items: &items[range.clone()],
            });
        }
        Ok(groups)
    }
}

fn resolved_color(raw: &str, meter: &OperationWorkMeter) -> Result<SceneColor> {
    resolved_fill(raw, meter)?.ok_or_else(|| unsupported(meter, "unresolved-paint"))
}

fn resolved_fill(raw: &str, meter: &OperationWorkMeter) -> Result<Option<SceneColor>> {
    admit_token(raw, meter)?;
    let raw = raw.trim();
    if raw.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    let color = merman_model::css_color::parse(raw)
        .ok_or_else(|| unsupported(meter, "unresolved-paint"))?
        .rgba;
    meter.checkpoint(OperationPhase::Emit)?;
    Ok(Some(color))
}

fn solid(color: Color) -> SceneColor {
    let [red, green, blue, alpha] = color.channels().map(f64::from);
    SceneColor {
        red,
        green,
        blue,
        alpha: alpha / 255.0,
    }
}

fn compact_canvas(
    background: Option<Color>,
    policy: SequenceCompactPolicy<'_>,
    meter: &OperationWorkMeter,
) -> Result<Option<SceneColor>> {
    let background = background.map(Paint::Solid);
    let paint = background.as_ref().or(policy.canvas);
    // A fully transparent canvas suppresses the theme's texture overlays.
    if matches!(paint, Some(Paint::Solid(color)) if color.channels()[3] == 0) {
        return Ok(None);
    }
    if policy
        .textures
        .iter()
        .any(|texture| !matches!(texture, Texture::None))
    {
        return Err(unsupported(meter, "canvas-texture"));
    }
    match paint {
        None => Ok(None),
        Some(Paint::Solid(color)) => Ok(Some(solid(*color))),
        Some(_) => Err(unsupported(meter, "canvas-paint")),
    }
}

fn bounds(node: &LayoutNode) -> SceneBox {
    let (x, y) = node_left_top(node);
    SceneBox {
        x,
        y,
        width: node.width,
        height: node.height,
    }
}

fn project_actor_shadows(
    projected: &mut Projected<'_>,
    shadows: HardShadows<'_>,
    actor_order: &[String],
    nodes: &FxHashMap<&str, &LayoutNode>,
    mirror: bool,
    radius: f64,
) -> Result<Option<Bounds>> {
    if shadows.layer_count() == 0 {
        return Ok(None);
    }
    let start = projected.items.len();
    let checks = SequenceEmitCheckpoints::for_emit(projected.meter);
    let placements = if mirror {
        &["top", "bottom"][..]
    } else {
        &["top"][..]
    };
    let mut depth_bounds: Option<kurbo::Rect> = None;
    for (index, id) in actor_order.iter().enumerate() {
        checks.checkpoint_loop(index)?;
        for placement in placements {
            let node = nodes
                .get(format!("actor-{placement}-{id}").as_str())
                .ok_or_else(|| invalid("Sequence compact actor is missing prepared placement"))?;
            let surface = bounds(node);
            for shadow in shadows.rectangles(surface, radius) {
                projected.item(Item::Rect(shadow))?;
            }
            let shadow_bounds = shadows.bounds(surface);
            depth_bounds =
                Some(depth_bounds.map_or(shadow_bounds, |bounds| bounds.union(shadow_bounds)));
        }
    }
    projected.group(SceneRole::Depth, start)?;
    Ok(depth_bounds.map(|bounds| Bounds {
        min_x: bounds.x0,
        min_y: bounds.y0,
        max_x: bounds.x1,
        max_y: bounds.y1,
    }))
}

fn stroke(color: SceneColor, width: f64) -> SceneStroke {
    SceneStroke::new(color, width)
}

fn surface(fill: &str, border: &str, width: f64, meter: &OperationWorkMeter) -> Result<ScenePaint> {
    Ok(ScenePaint {
        fill: Some(resolved_color(fill, meter)?),
        stroke: Some(stroke(resolved_color(border, meter)?, width)),
    })
}

fn admit_text(raw: &str, wrapped: bool, meter: &OperationWorkMeter) -> Result<()> {
    admit_token(raw, meter)?;
    if wrapped {
        return Err(unsupported(meter, "soft-wrap"));
    }
    Ok(())
}

fn hard_breaks<'text>(raw: &'text str, meter: &OperationWorkMeter) -> Result<Vec<&'text str>> {
    admit_token(raw, meter)?;
    let lines = split_mermaid_common_br_lines(raw);
    meter.checkpoint(OperationPhase::Emit)?;
    Ok(lines)
}

fn actor<'a>(
    projected: &mut Projected<'a>,
    node: &LayoutNode,
    description: &'a str,
    radius: f64,
    paint: ScenePaint,
    size: f64,
    (prepared, style): (Option<&'a PreparedMathLabel>, SceneTextStyle<'static>),
) -> Result<()> {
    projected.item(Item::Rect(SceneRect {
        bounds: bounds(node),
        radius,
        paint,
    }))?;
    if projected.math_label(
        description,
        prepared,
        MathPlacement {
            center_x: node.x,
            y: node.y,
            vertical_anchor: 0.5,
            reserved_bounds: Some(bounds(node)),
        },
        (TextRole::Actor, style),
    )? {
        return Ok(());
    }
    let lines = hard_breaks(description, projected.meter)?;
    let line_count = lines.len();
    for (index, raw) in lines.into_iter().enumerate() {
        let label = Label::decoded(raw, projected.meter)?;
        if !label.text.is_empty() {
            projected.item(Item::Text {
                label,
                role: TextRole::Actor,
                position: [node.x, node.y],
                dy: actor_label_dy(index, line_count, size),
                anchor: SceneTextAnchor::Middle,
                baseline: SceneTextBaseline::Central,
                reserved_bounds: Some(bounds(node)),
            })?;
        }
    }
    Ok(())
}

struct DrawnRows {
    role: TextRole,
    origin: [f64; 2],
    anchor: SceneTextAnchor,
    margin: f64,
    reserved_bounds: SceneBox,
}

fn drawn_rows<'a>(
    projected: &mut Projected<'a>,
    raw: &'a str,
    rows: DrawnRows,
    prepared: &SequencePreparedArtifact,
    config: &PresentationConfig,
    measurer: &dyn TextMeasurer,
) -> Result<()> {
    let typography = prepared.typography();
    let (role, node) = match rows.role {
        TextRole::Note => (typography.note(), SequenceDrawnTextNode::Tspan),
        _ => (typography.message(), SequenceDrawnTextNode::Direct),
    };
    let style = role.measurement_style();
    let drawn = sequence_drawn_text_style(style, config);
    let checkpoints = SequenceEmitCheckpoints::for_emit(projected.meter);
    let mut preceding_height = 0.0;
    for raw_line in hard_breaks(raw, projected.meter)? {
        let mut label = Label::decoded(raw_line, projected.meter)?;
        if label.text.is_empty() {
            label.text = Cow::Borrowed("\u{200b}");
        }
        let y = sequence_drawn_text_y(rows.origin[1], rows.margin, preceding_height);
        if rows.margin > 0.0 {
            preceding_height += measure_sequence_drawn_line_height(
                measurer,
                &label.text,
                &drawn,
                node,
                checkpoints.text(),
            )?;
        }
        projected.item(Item::Text {
            label,
            role: rows.role,
            position: [rows.origin[0], y],
            dy: role.terminal_text_style().font_size,
            anchor: rows.anchor,
            baseline: SceneTextBaseline::Middle,
            reserved_bounds: Some(rows.reserved_bounds),
        })?;
    }
    Ok(())
}

fn project_number_badge(
    projected: &mut Projected<'_>,
    font: &mut Option<TerminalFont>,
    prepared: &SequencePreparedArtifact,
    number: f64,
    center: [f64; 2],
    fill: SceneColor,
) -> Result<Bounds> {
    if font.is_none() {
        let typography = prepared.typography();
        let message = typography.message();
        let classic;
        let text_style = if message.native_terminal_style().is_some()
            || message.fixed_size_terminal_style().is_some()
        {
            message.terminal_text_style()
        } else {
            classic = TextStyle {
                font_family: Some("sans-serif".to_owned()),
                ..TextStyle::default()
            };
            &classic
        };
        *font = Some(TerminalFont::resolve(
            SequenceTerminalTextStyle {
                text_style,
                foreground: &typography.compat_binding().sequence_number,
            },
            projected.meter,
        )?);
    }
    let label = Label::retain(Cow::Owned(format_sequence_number(number)), projected.meter)?;
    let circle = SceneCircle {
        center,
        radius: css::SEQUENCE_NUMBER_PAINT_RADIUS,
        paint: ScenePaint {
            fill: Some(fill),
            stroke: None,
        },
    };
    projected.item(Item::Circle(circle))?;
    projected.item(Item::Text {
        label,
        role: TextRole::SequenceNumber,
        position: [center[0], center[1] + 4.0],
        dy: 0.0,
        anchor: SceneTextAnchor::Middle,
        baseline: SceneTextBaseline::Alphabetic,
        reserved_bounds: None,
    })?;
    let [center_x, center_y] = circle.center.map(canonicalize_number);
    let diameter = 2.0 * circle.radius;
    Ok(Bounds::from_center(center_x, center_y, diameter, diameter))
}

fn allow_message(message: &SequenceMessage, meter: &OperationWorkMeter) -> Result<()> {
    match message.semantic_kind() {
        SequenceMessageKind::Signal => {
            if message.central_decoration() != Some(SequenceCentralDecoration::None) {
                return Err(unsupported(meter, "central-decoration"));
            }
            let semantics = message
                .signal_semantics()
                .ok_or_else(|| invalid("Sequence compact signal lacks semantics"))?;
            if [semantics.source_marker, semantics.target_marker]
                .into_iter()
                .any(|marker| {
                    !matches!(
                        marker,
                        SequenceMessageMarker::None | SequenceMessageMarker::Filled
                    )
                })
            {
                return Err(unsupported(meter, "signal-marker"));
            }
            admit_text(message.message_text(), message.wrap, meter)
        }
        SequenceMessageKind::Note => admit_text(message.message_text(), message.wrap, meter),
        SequenceMessageKind::ActivationStart
        | SequenceMessageKind::ActivationEnd
        | SequenceMessageKind::Autonumber => Ok(()),
        _ => Err(unsupported(meter, "sequence-control")),
    }
}

/// Emits a complete compact Sequence SVG or rejects content outside the pilot.
#[cfg(all(feature = "diagram-sequence", feature = "native-compact"))]
pub fn render_compact(
    request: &SequenceSvgRequest<'_>,
    policy: SequenceCompactPolicy<'_>,
) -> Result<String> {
    let sidecar = prepare_sequence_compact(request, policy)?;
    sidecar.write_svg(request.diagram_id)
}

/// Projects the same positioned and styled scene used by NativeCompact SVG.
pub fn with_compact_scene<T>(
    request: &SequenceSvgRequest<'_>,
    policy: SequenceCompactPolicy<'_>,
    visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgId<'_>) -> merman_render_core::Result<T>,
) -> Result<T> {
    let sidecar = prepare_sequence_compact(request, policy)?;
    sidecar.with_scene(request.diagram_id, visit)
}

struct SequenceCompactPrepared<'a> {
    viewport: SceneViewport,
    accessible_title: Option<Label<'a>>,
    description: Option<Label<'a>>,
    marker: Option<SceneMarker<'static>>,
    fonts: [Option<TerminalFont>; TextRole::COUNT],
    projected: Projected<'a>,
}

impl SequenceCompactPrepared<'_> {
    #[cfg(all(feature = "diagram-sequence", feature = "native-compact"))]
    fn write_svg(&self, diagram_id: SvgId<'_>) -> Result<String> {
        self.with_scene(diagram_id, |scene, layers, id| {
            merman_render_core::paint_scene::write_svg_with_edge_layers(
                scene,
                id,
                self.projected.meter,
                layers,
            )
        })
    }

    fn with_scene<T>(
        &self,
        diagram_id: SvgId<'_>,
        visit: impl FnOnce(
            &PaintScene<'_>,
            SceneEdgeLayers<'_>,
            SvgId<'_>,
        ) -> merman_render_core::Result<T>,
    ) -> Result<T> {
        let meter = self.projected.meter;
        meter.checkpoint(OperationPhase::Emit)?;
        let families = self
            .fonts
            .each_ref()
            .map(|font| font.as_ref().map(TerminalFont::families));
        let styles = std::array::from_fn(|index| {
            self.fonts[index]
                .as_ref()
                .zip(families[index].as_deref())
                .map(|(font, families)| font.scene_style(families))
        });
        let items = self.projected.views(&styles)?;
        let groups = self.projected.groups(&items)?;
        let scene = PaintScene {
            viewport: self.viewport,
            metadata: SceneMetadata {
                title: self
                    .accessible_title
                    .as_ref()
                    .map(|label| label.text.as_ref()),
                description: self.description.as_ref().map(|label| label.text.as_ref()),
            },
            markers: self.marker.as_slice(),
            groups: &groups,
        };
        Ok(visit(&scene, SceneEdgeLayers::default(), diagram_id)?)
    }
}

fn prepare_sequence_compact<'a>(
    request: &SequenceSvgRequest<'a>,
    policy: SequenceCompactPolicy<'_>,
) -> Result<SequenceCompactPrepared<'a>> {
    let prepared = request.prepared;
    let config = request.config;
    let meter = request.work_meter;
    let checks = SequenceEmitCheckpoints::for_emit(meter);
    checks.checkpoint()?;
    let model = prepared.model_for_render(request.semantic);
    let layout = prepared.layout();
    let compat = prepared.typography().compat_binding();
    let native = prepared.native();
    let root = ResolvedRootConfig::from_presentation(config);
    if has_authored_css(config.get_str("themeCSS").unwrap_or(""), meter)? {
        if !policy.allows_trusted_theme_css {
            return Err(Error::UntrustedThemeCss.into());
        }
        return Err(unsupported(meter, "authored-css"));
    }
    if compat.actor_palette.enabled() || root.look().as_str() != "classic" {
        return Err(unsupported(meter, "sequence-look-or-palette"));
    }
    let elevation = native.map_or(&Elevation::Flat, |theme| &theme.elevation);
    let shadows =
        HardShadows::resolve(elevation).ok_or_else(|| unsupported(meter, "sequence-elevation"))?;
    if !model.boxes.is_empty() {
        return Err(unsupported(meter, "box-frame"));
    }
    for (index, actor_id) in model.actor_order.iter().enumerate() {
        checks.checkpoint_loop(index)?;
        admit_token(actor_id, meter)?;
        let actor = model
            .actors
            .get(actor_id)
            .ok_or_else(|| invalid("Sequence compact actor lookup failed"))?;
        if actor.actor_type != "participant"
            || !actor.properties.is_empty()
            || !actor.links.is_empty()
            || model.actor_lifecycle_at(index).is_some()
        {
            return Err(unsupported(meter, "actor-kind-or-interaction"));
        }
        admit_text(&actor.description, actor.wrap, meter)?;
    }
    let message_admission = frames::admit_messages(model, prepared, meter)?;

    let canvas = compact_canvas(request.canvas_background, policy, meter)?;
    let has_root_canvas = native.is_some() || request.canvas_background.is_some();
    let mut settings =
        SequenceRenderSettings::from_resolved_typography(config, prepared.typography());
    settings.apply_density(prepared.native(), config);
    let native_width = native.map(|theme| theme.form.stroke_width as f32);
    let native_radius = native.map(|theme| theme.form.radius as f32);
    let connector_width = native.map(|theme| theme.connector_width());
    let header_radius = native_radius.map_or(3.0, f64::from);
    let overlay_radius = native_radius.map_or(0.0, f64::from);
    let overlay_width = native_width.map_or(1.0, f64::from);
    let header_width = native_width
        .map(f64::from)
        .or(compat.native_stroke_width)
        .ok_or_else(|| unsupported(meter, "actor-stroke-width"))?;
    let actor_paint = surface(
        &compat.actor_fill,
        &compat.actor_border,
        header_width,
        meter,
    )?;
    let note_paint = surface(&compat.note_fill, &compat.note_border, overlay_width, meter)?;
    let activation_paint = surface(
        &compat.activation_fill,
        &compat.activation_border,
        overlay_width,
        meter,
    )?;
    let signal_color = resolved_color(&compat.signal_color, meter)?;
    let lifeline = stroke(
        resolved_color(&compat.actor_line, meter)?,
        css::lifeline_effective_stroke_width(native_width),
    );
    let resolve_font = |surface| {
        TerminalFont::resolve(prepared.typography().terminal_text_style(surface), meter).map(Some)
    };
    let mut fonts = [
        resolve_font(SequenceTextSurface::ParticipantLabel)?,
        resolve_font(SequenceTextSurface::MessageLabel)?,
        resolve_font(SequenceTextSurface::NoteLabel)?,
        None,
        None,
        None,
        None,
    ];
    let framed = !layout.frames.is_empty();
    if framed {
        fonts[TextRole::ControlKeyword as usize] =
            resolve_font(SequenceTextSurface::ControlKeyword)?;
        fonts[TextRole::ControlTitle as usize] =
            resolve_font(SequenceTextSurface::ControlPrimaryTitle)?;
    }
    let math_style = |role: TextRole| {
        fonts[role as usize]
            .as_ref()
            .map(|font| font.scene_style(&[]))
            .ok_or_else(|| invalid("Sequence compact math font is unavailable"))
    };
    let actor_math_style = math_style(TextRole::Actor)?;
    let message_math_style = math_style(TextRole::Message)?;
    let note_math_style = math_style(TextRole::Note)?;
    let block_math_style = framed
        .then(|| math_style(TextRole::ControlTitle))
        .transpose()?;

    let mut nodes: FxHashMap<&str, &LayoutNode> = FxHashMap::default();
    meter.charge_emit_work(layout.nodes.len())?;
    nodes
        .try_reserve(layout.nodes.len())
        .map_err(|_| invalid("unable to allocate Sequence compact node lookup"))?;
    for (index, node) in layout.nodes.iter().enumerate() {
        checks.checkpoint_loop(index)?;
        admit_token(&node.id, meter)?;
        nodes.insert(&node.id, node);
    }
    let mut edges: FxHashMap<&str, &LayoutEdge> = FxHashMap::default();
    meter.charge_emit_work(layout.edges.len())?;
    edges
        .try_reserve(layout.edges.len())
        .map_err(|_| invalid("unable to allocate Sequence compact edge lookup"))?;
    for (index, edge) in layout.edges.iter().enumerate() {
        checks.checkpoint_loop(index)?;
        admit_token(&edge.id, meter)?;
        edges.insert(&edge.id, edge);
    }

    let mut projected = Projected {
        meter,
        items: Vec::new(),
        groups: Vec::new(),
        uses_arrow: false,
        path_commands: Vec::new(),
        math_fallback: policy.math_fallback,
    };
    frames::project_backgrounds(
        &mut projected,
        model,
        prepared,
        &nodes,
        &settings.rect_default_fill,
        message_admission.rect_count,
    )?;
    let actor_shadow_bounds = project_actor_shadows(
        &mut projected,
        shadows,
        &model.actor_order,
        &nodes,
        settings.mirror_actors,
        header_radius,
    )?;
    let mut lifeline_bounds = None;
    for placement in if settings.mirror_actors {
        &["bottom", "top"][..]
    } else {
        &["top"][..]
    } {
        for (index, id) in model.actor_order.iter().enumerate().rev() {
            checks.checkpoint_loop(index)?;
            let participant = &model.actors[id];
            let node = nodes
                .get(format!("actor-{placement}-{id}").as_str())
                .ok_or_else(|| invalid("Sequence compact actor is missing prepared placement"))?;
            let start = projected.items.len();
            if *placement == "top" {
                let bottom = nodes
                    .get(format!("actor-bottom-{id}").as_str())
                    .ok_or_else(|| invalid("Sequence compact actor is missing its lifeline end"))?;
                let (y1, y2) = lifeline_endpoints(
                    node,
                    bottom,
                    edges.get(format!("lifeline-{id}").as_str()).copied(),
                );
                if has_root_canvas {
                    actor_effect::include_lifeline_paint_bounds(
                        &mut lifeline_bounds,
                        node.x,
                        y1,
                        y2,
                        lifeline.width,
                    );
                }
                projected.line([node.x, y1], [node.x, y2], lifeline, [None, None])?;
            }
            actor(
                &mut projected,
                node,
                &participant.description,
                header_radius,
                actor_paint,
                settings.actor_text_style.font_size,
                (
                    prepared
                        .math_sidecar()
                        .terminal_for_occurrence(&SequenceMathOccurrence::Actor(index)),
                    actor_math_style,
                ),
            )?;
            projected.group(SceneRole::Node, start)?;
        }
    }

    let mut frame_projection = block_math_style
        .map(|style| frames::FrameProjection::prepare(request, model, &settings, &nodes, style))
        .transpose()?;
    let geometry = prepared.activation_geometry();
    let mut activation_bounds = None;
    let mut note_bounds = None;
    for (index, message) in model.messages.iter().enumerate() {
        checks.checkpoint_loop(index)?;
        if let Some(group) = geometry.group_for_start(&message.id).flatten() {
            let activation = layout
                .activations
                .get(group.layout_index)
                .ok_or_else(|| invalid("Sequence compact activation has a missing rectangle"))?;
            if let Some(width) = native_width {
                include_rect_stroke_bounds(
                    &mut activation_bounds,
                    [
                        activation.x,
                        activation.y,
                        activation.width,
                        activation.height,
                    ],
                    f64::from(width),
                );
            }
            let start = projected.items.len();
            projected.item(Item::Rect(SceneRect {
                bounds: SceneBox {
                    x: activation.x,
                    y: activation.y,
                    width: activation.width,
                    height: activation.height,
                },
                radius: overlay_radius,
                paint: activation_paint,
            }))?;
            projected.group(SceneRole::Activation, start)?;
        }
        if message.semantic_kind() == SequenceMessageKind::Note {
            let note = nodes
                .get(format!("note-{}", message.id).as_str())
                .ok_or_else(|| invalid("Sequence compact note has a missing rectangle"))?;
            let rect = bounds(note);
            let margin = settings.note_margin;
            if let Some(width) = native_width {
                include_rect_stroke_bounds(
                    &mut note_bounds,
                    [rect.x, rect.y, rect.width, rect.height],
                    f64::from(width),
                );
            }
            let (origin, anchor) = note_label_position(
                rect.x,
                rect.y,
                rect.width,
                margin,
                config.get_str("sequence.noteAlign"),
            );
            let start = projected.items.len();
            projected.item(Item::Rect(SceneRect {
                bounds: rect,
                radius: overlay_radius,
                paint: note_paint,
            }))?;
            if !projected.math_label(
                message.message_text(),
                prepared
                    .math_sidecar()
                    .terminal_for_occurrence(&SequenceMathOccurrence::Note(index)),
                MathPlacement {
                    center_x: rect.x + rect.width / 2.0,
                    y: rect.y + rect.height / 2.0,
                    vertical_anchor: 0.5,
                    reserved_bounds: Some(rect),
                },
                (TextRole::Note, note_math_style),
            )? {
                drawn_rows(
                    &mut projected,
                    message.message_text(),
                    DrawnRows {
                        role: TextRole::Note,
                        origin,
                        anchor: scene_anchor(anchor),
                        margin,
                        reserved_bounds: rect,
                    },
                    prepared,
                    config,
                    request.measurer,
                )?;
            }
            projected.group(SceneRole::Note, start)?;
        }
        if let Some(projection) = &mut frame_projection
            && let Some(frame) = frames::placed_frame(prepared, index)
        {
            projection.project(&mut projected, frame)?;
        }
    }

    let always_number = config.get_bool("sequence.showSequenceNumbers") == Some(true);
    let mut numbering = (always_number || message_admission.has_visible_autonumber)
        .then(|| SequenceNumbering::new(always_number, settings.activation_width));
    let mut compact_message_paint = SequenceMessagePaintPlan::default();
    for (index, message) in model.messages.iter().enumerate() {
        checks.checkpoint_loop(index)?;
        let Some(semantics) = message.signal_semantics() else {
            if let Some(numbering) = &mut numbering {
                let kind = message.semantic_kind();
                if matches!(
                    kind,
                    SequenceMessageKind::Autonumber
                        | SequenceMessageKind::ActivationStart
                        | SequenceMessageKind::ActivationEnd
                ) {
                    meter.charge_emit_work(1)?;
                    numbering.handle_directive(message, kind, &nodes);
                }
            }
            continue;
        };
        let edge = edges
            .get(format!("msg-{}", message.id).as_str())
            .ok_or_else(|| invalid("Sequence compact signal has a missing route"))?;
        let [from, to, ..] = edge.points.as_slice() else {
            return Err(invalid("Sequence compact signal lacks directed endpoints"));
        };
        if !message.message_text().is_empty() {
            let label = edge
                .label
                .as_ref()
                .ok_or_else(|| invalid("Sequence compact signal lacks its prepared label"))?;
            let margin = settings.wrap_padding;
            let (x, anchor) = message_label_x(
                label.x,
                from.x,
                to.x,
                (from.x - to.x).abs().max(0.0),
                margin,
                &settings.message_align,
            );
            let start = projected.items.len();
            let anchor = scene_anchor(anchor);
            let x = x.round();
            let reserved_bounds = SceneBox {
                x: x - match anchor {
                    SceneTextAnchor::Start => 0.0,
                    SceneTextAnchor::Middle => label.width / 2.0,
                    SceneTextAnchor::End => label.width,
                },
                y: label.y,
                width: label.width,
                height: label.height,
            };
            if !projected.math_label(
                message.message_text(),
                prepared
                    .math_sidecar()
                    .terminal_for_occurrence(&SequenceMathOccurrence::Message(index)),
                MathPlacement {
                    center_x: (from.x + to.x) / 2.0,
                    y: from.y,
                    vertical_anchor: 1.0,
                    reserved_bounds: Some(reserved_bounds),
                },
                (TextRole::Message, message_math_style),
            )? {
                drawn_rows(
                    &mut projected,
                    message.message_text(),
                    DrawnRows {
                        role: TextRole::Message,
                        origin: [x, label.y],
                        anchor,
                        margin,
                        reserved_bounds,
                    },
                    prepared,
                    config,
                    request.measurer,
                )?;
            }
            projected.group(SceneRole::EdgeLabel, start)?;
        }
        let markers = [semantics.source_marker, semantics.target_marker]
            .map(|marker| (marker == SequenceMessageMarker::Filled).then_some(SceneMarkerRef(0)));
        let start = projected.items.len();
        let shaft = SceneStroke {
            dash: (semantics.stroke == SequenceMessageStroke::Dotted).then_some([3.0, 3.0]),
            ..stroke(signal_color, connector_width.unwrap_or(1.5))
        };
        let is_self = message.from == message.to;
        if is_self {
            let actor = message
                .from
                .as_deref()
                .ok_or_else(|| invalid("Sequence compact self-message lacks an actor"))?;
            let points = self_message_points(
                edge,
                &nodes,
                actor,
                settings.actor_height,
                settings.right_angles,
            );
            let [origin, first, second, end] = points.map(|(axis_x, axis_y)| [axis_x, axis_y]);
            let paint = ScenePaint {
                fill: None,
                stroke: Some(shaft),
            };
            if settings.right_angles {
                projected.path(
                    &[
                        ScenePathCommand::MoveTo(origin),
                        ScenePathCommand::LineTo(first),
                        ScenePathCommand::LineTo(second),
                        ScenePathCommand::LineTo(end),
                    ],
                    paint,
                    markers,
                )?;
            } else {
                projected.path(
                    &[
                        ScenePathCommand::MoveTo(origin),
                        ScenePathCommand::CubicTo {
                            control1: first,
                            control2: second,
                            end,
                        },
                    ],
                    paint,
                    markers,
                )?;
            }
            if connector_width.is_none() {
                let emitted = points.map(|(axis_x, axis_y)| {
                    (canonicalize_number(axis_x), canonicalize_number(axis_y))
                });
                compact_message_paint.include_shaft(emitted, shaft.width, semantics);
            }
        } else {
            projected.line([from.x, from.y], [to.x, to.y], shaft, markers)?;
        }
        if let Some(numbering) = &mut numbering {
            meter.charge_emit_work(1)?;
            if let Some(number) = numbering.advance_signal() {
                let center_x = numbering
                    .marker_x(&nodes, message, from.x, to.x)
                    .unwrap_or(from.x);
                let badge_bounds = project_number_badge(
                    &mut projected,
                    &mut fonts[TextRole::SequenceNumber as usize],
                    prepared,
                    number,
                    [center_x, from.y],
                    signal_color,
                )?;
                compact_message_paint.include_bounds(badge_bounds);
            }
        }
        projected.group(SceneRole::Edge, start)?;
    }

    let title_lines = prepared.diagram_title_lines();
    if !title_lines.is_empty() {
        let mut style = prepared.typography().base_measurement_style();
        if native.is_none() {
            admit_token(&compat.font_size_css, meter)?;
            style.font_size = resolve_explicit_css_absolute_font_size_px(&compat.font_size_css)
                .filter(|size| size.is_finite() && *size > 0.0)
                .ok_or_else(|| unsupported(meter, "title-font-size"))?;
        }
        let native_foreground = native.map(|theme| theme.title.to_string());
        fonts[TextRole::DiagramTitle as usize] = Some(TerminalFont::resolve(
            SequenceTerminalTextStyle {
                text_style: &style,
                foreground: native_foreground.as_deref().unwrap_or(&compat.text_color),
            },
            meter,
        )?);
        let start = projected.items.len();
        for title in title_lines {
            projected.item(Item::Text {
                label: Label::prepare(&title.text, meter, decode_mermaid_entities_for_render_text)?,
                role: TextRole::DiagramTitle,
                position: [title.x, title.y],
                dy: 0.0,
                anchor: if native.is_some() {
                    SceneTextAnchor::Middle
                } else {
                    SceneTextAnchor::Start
                },
                baseline: SceneTextBaseline::Alphabetic,
                reserved_bounds: None,
            })?;
        }
        projected.group(SceneRole::Annotation, start)?;
    }

    let message_paint = SequenceMessagePaintPlan::prepare(
        model,
        &nodes,
        &edges,
        native,
        settings.right_angles,
        settings.actor_height,
        checks,
    )?;
    let root_bounds = sequence_root_bounds(
        layout,
        native_width.map(f64::from).unwrap_or(0.0) / 2.0,
        &[
            message_paint.bounds.as_ref(),
            compact_message_paint.bounds.as_ref(),
            note_bounds.as_ref(),
            activation_bounds.as_ref(),
            lifeline_bounds.as_ref(),
            frame_projection
                .as_ref()
                .and_then(|projection| projection.bounds.as_ref()),
            actor_shadow_bounds.as_ref(),
        ],
    );
    let view_box = request
        .viewport
        .plan(RootViewportSpec::responsive(root_bounds))?
        .view_box()
        .ok_or_else(|| invalid("Sequence compact viewport has no viewBox"))?;

    let marker = projected.uses_arrow.then(|| {
        if let Some(spec) = message_paint.open_marker {
            return spec.compact(signal_color);
        }
        let arrowhead = sequence_arrowhead(
            native.map_or(MarkerStyle::Classic, |native| native.form.marker_style),
        );
        SceneMarker {
            view_box: None,
            reference: ARROWHEAD_REFERENCE,
            width: ARROWHEAD_SIZE[0],
            height: ARROWHEAD_SIZE[1],
            units: SceneMarkerUnits::UserSpaceOnUse,
            orient: SceneMarkerOrient::AutoStartReverse,
            round_stroke: false,
            extra_parts: &[],
            overflow_visible: None,
            commands: arrowhead.commands,
            paint: ScenePaint {
                fill: Some(signal_color),
                stroke: Some(stroke(signal_color, 1.0)),
            },
        }
    });
    let metadata_label =
        |label| Label::prepare(label, meter, decode_mermaid_entities_for_render_text);
    let accessible_title = model.acc_title.as_deref().map(metadata_label).transpose()?;
    let description = model.acc_descr.as_deref().map(metadata_label).transpose()?;
    checks.checkpoint()?;
    Ok(SequenceCompactPrepared {
        viewport: SceneViewport {
            view_box: SceneBox {
                x: view_box.min_x,
                y: view_box.min_y,
                width: view_box.width,
                height: view_box.height,
            },
            width: view_box.width,
            height: view_box.height,
            canvas,
        },
        accessible_title,
        description,
        marker,
        fonts,
        projected,
    })
}

fn scene_anchor(value: &str) -> SceneTextAnchor {
    match value {
        "start" => SceneTextAnchor::Start,
        "end" => SceneTextAnchor::End,
        _ => SceneTextAnchor::Middle,
    }
}

#[cfg(all(test, feature = "diagram-sequence", feature = "native-compact"))]
mod tests;
