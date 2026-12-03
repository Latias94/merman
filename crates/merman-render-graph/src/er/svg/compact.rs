use std::collections::HashMap;

use kurbo::{BezPath, Circle, PathEl, Point, Rect, Shape, Vec2};
#[cfg(feature = "layout-shoal")]
use merman_render_core::theme_svg::edge_label_background::TransparentCanvasCaption;
use merman_render_core::{
    entities::{decode_mermaid_entities_for_render_text, decode_svg_text_content_entities},
    mermaid_style::parse_css_absolute_length_px,
    paint_scene::{
        PaintScene, SceneBox, SceneClipCircle, SceneClipWindow, SceneColor, SceneEdgeLayers,
        SceneFontFamily, SceneGroup, SceneGroupEffects, SceneGroupTransform, SceneItem,
        SceneLineJoin, SceneMarker, SceneMarkerOrient, SceneMarkerPart, SceneMarkerRef,
        SceneMarkerUnits, SceneMetadata, ScenePaint, ScenePath, ScenePathCommand, SceneRect,
        SceneRole, SceneStroke, SceneText, SceneTextAnchor, SceneTextBaseline, SceneTextStyle,
        SceneViewport,
    },
    svg_output::SvgOutputProfile,
    text::{FontStyle, TextStyle, parse_css_font_stack, resolve_css_font_weight},
    theme_svg::edge_label_background::literal_opacity,
};
use merman_theme_contract::v2::{Elevation, FamilyTheme, Paint, ShadowLayer};

use super::{
    super::{
        ErEntitySourceStyle,
        markers::{CIRCLE_RADIUS, cardinality_glyph},
    },
    *,
};

pub struct ErCompactRequest<'a> {
    pub layout: ErPreparedSvgLayout<'a>,
    pub model: &'a ErDiagramModel,
    pub entity_theme: &'a ErEntityThemePlan,
    pub config: &'a PresentationConfig,
    pub diagram_title: Option<&'a str>,
    pub native_theme: Option<&'a FamilyTheme>,
    pub standard_debug: bool,
    pub trusted_theme_css: bool,
    #[cfg(feature = "layout-shoal")]
    pub title_cutouts: &'a [Rect],
}

pub fn with_native_compact_scene<T>(
    request: ErCompactRequest<'_>,
    measurer: &dyn TextMeasurer,
    context: &ErSvgContext<'_>,
    visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgId<'_>) -> Result<T>,
) -> Result<T> {
    let meter = context.work_meter;
    meter.checkpoint(OperationPhase::Emit)?;
    let binding = request.entity_theme.css_binding();
    if !request.standard_debug {
        return Err(unsupported("er-diagnostics"));
    }
    if binding.render_settings.diagram_look == "handDrawn"
        || binding
            .native
            .as_ref()
            .is_some_and(|style| style.edge_style == EdgeStyle::Sketch)
    {
        return Err(unsupported("er-hand-drawn"));
    }
    if merman_render_core::config::ResolvedRootConfig::from_presentation(request.config)
        .has_non_blank_theme_css()
    {
        return Err(if request.trusted_theme_css {
            unsupported("er-authored-css")
        } else {
            Error::UntrustedThemeCss
        });
    }
    if binding.gradient.is_some()
        || request.native_theme.is_some_and(|theme| {
            matches!(theme.roles.canvas, Paint::LinearGradient(_))
                && context.canvas_background.is_none()
        })
        || context.canvas_has_texture
    {
        return Err(unsupported("er-canvas-material"));
    }
    let shadows = match request.native_theme.map(|theme| &theme.elevation) {
        None | Some(Elevation::Flat) => &[][..],
        Some(Elevation::Shadows { layers }) if layers.iter().all(|layer| layer.blur == 0.0) => {
            layers.as_ref()
        }
        _ => return Err(unsupported("er-elevation")),
    };
    let mut collector = Collector {
        meter,
        shadows,
        shadow_bounds: None,
        viewport: None,
        canvas: context
            .canvas_background
            .map(solid)
            .filter(|color| color.alpha > 0.0),
        depth: Vec::new(),
        groups: Vec::new(),
        markers: Vec::new(),
        marker_indices: HashMap::new(),
    };
    paint_er(
        request.layout,
        request.model,
        request.entity_theme,
        request.config,
        request.diagram_title,
        measurer,
        context,
        #[cfg(feature = "layout-shoal")]
        request.title_cutouts,
        Some(&mut collector),
    )?;
    collector.visit(request.model, context.diagram_id, visit)
}

fn unsupported(reason: &'static str) -> Error {
    Error::UnsupportedSvgOutputProfile {
        profile: SvgOutputProfile::NativeCompact,
        reason,
    }
}

fn invalid(message: &str) -> Error {
    Error::InvalidModel {
        message: message.to_owned(),
    }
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

fn paint(value: &str) -> Result<Option<SceneColor>> {
    if value.trim().eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    let color = merman_model::css_color::parse(value.trim())
        .ok_or_else(|| unsupported("er-paint"))?
        .rgba;
    Ok((color.alpha > 0.0).then_some(color))
}

fn ink(value: &str) -> Result<SceneColor> {
    Ok(paint(value)?.unwrap_or_else(|| solid(Color::TRANSPARENT)))
}

fn bounds(rect: Rect) -> SceneBox {
    SceneBox {
        x: rect.x0,
        y: rect.y0,
        width: rect.width(),
        height: rect.height(),
    }
}

fn rect_item(
    rect: Rect,
    radius: f64,
    fill: Option<SceneColor>,
    stroke: Option<SceneStroke>,
) -> SceneRect {
    SceneRect {
        bounds: bounds(rect),
        radius,
        paint: ScenePaint { fill, stroke },
    }
}

fn path_commands(path: &BezPath) -> Vec<ScenePathCommand> {
    let coordinates = |point: Point| [point.x, point.y];
    path.elements()
        .iter()
        .map(|element| match *element {
            PathEl::MoveTo(point) => ScenePathCommand::MoveTo(coordinates(point)),
            PathEl::LineTo(point) => ScenePathCommand::LineTo(coordinates(point)),
            PathEl::QuadTo(control, end) => ScenePathCommand::QuadTo {
                control: coordinates(control),
                end: coordinates(end),
            },
            PathEl::CurveTo(control1, control2, end) => ScenePathCommand::CubicTo {
                control1: coordinates(control1),
                control2: coordinates(control2),
                end: coordinates(end),
            },
            PathEl::ClosePath => ScenePathCommand::Close,
        })
        .collect()
}

struct OwnedPath {
    commands: Vec<ScenePathCommand>,
    paint: ScenePaint,
    markers: [Option<SceneMarkerRef>; 2],
    window: Option<Window>,
}

impl OwnedPath {
    fn new(commands: Vec<ScenePathCommand>, paint: ScenePaint) -> Self {
        Self {
            commands,
            paint,
            markers: [None; 2],
            window: None,
        }
    }

    fn borrow(&self) -> SceneItem<'_> {
        let path = ScenePath {
            commands: &self.commands,
            paint: self.paint,
            start_marker: self.markers[0],
            end_marker: self.markers[1],
        };
        match &self.window {
            Some(window) => SceneItem::WindowedPath {
                path,
                window: SceneClipWindow {
                    frame: window.frame,
                    cutouts: &window.holes,
                    circle_cutouts: &window.circles,
                    separate_markers: false,
                },
            },
            None => SceneItem::Path(path),
        }
    }
}

#[derive(Clone)]
struct Window {
    frame: Rect,
    holes: Vec<Rect>,
    circles: Vec<SceneClipCircle>,
}

struct OwnedText {
    text: String,
    family: String,
    size: f64,
    weight: Option<u16>,
    style: FontStyle,
    color: SceneColor,
    position: [f64; 2],
    anchor: SceneTextAnchor,
    baseline: SceneTextBaseline,
}

enum Item {
    Rect(SceneRect),
    Path(OwnedPath),
    Text(OwnedText),
}

struct Group {
    id: Option<String>,
    role: SceneRole,
    effects: Option<SceneGroupEffects>,
    items: Vec<Item>,
}

impl Group {
    fn new(role: SceneRole, id: Option<&str>) -> Self {
        Self {
            id: id.map(str::to_owned),
            role,
            effects: None,
            items: Vec::new(),
        }
    }

    fn rect(
        &mut self,
        rect: Rect,
        radius: f64,
        fill: Option<SceneColor>,
        stroke: Option<SceneStroke>,
    ) {
        self.items
            .push(Item::Rect(rect_item(rect, radius, fill, stroke)));
    }

    fn path(&mut self, path: &BezPath, fill: Option<SceneColor>, stroke: Option<SceneStroke>) {
        self.items.push(Item::Path(OwnedPath::new(
            path_commands(path),
            ScenePaint { fill, stroke },
        )));
    }
}

struct Marker {
    reference: [f64; 2],
    width: f64,
    height: f64,
    units: SceneMarkerUnits,
    parts: Vec<(Vec<ScenePathCommand>, ScenePaint)>,
}

type MarkerKey = (String, String, Option<[u8; 4]>, String);

pub(super) struct Collector<'a> {
    meter: &'a OperationWorkMeter,
    shadows: &'a [ShadowLayer],
    shadow_bounds: Option<Rect>,
    viewport: Option<SceneViewport>,
    canvas: Option<SceneColor>,
    depth: Vec<Group>,
    groups: Vec<Group>,
    markers: Vec<Marker>,
    marker_indices: HashMap<MarkerKey, SceneMarkerRef>,
}

impl Collector<'_> {
    pub(super) fn set_viewport(&mut self, plan: &root_svg::RootViewportPlan) -> Result<()> {
        let view = plan
            .view_box()
            .ok_or_else(|| invalid("ER compact viewport requires a viewBox"))?;
        self.viewport = Some(SceneViewport {
            view_box: bounds(Rect::from_origin_size(
                (view.min_x, view.min_y),
                (view.width, view.height),
            )),
            width: view.width,
            height: view.height,
            canvas: self.canvas,
        });
        Ok(())
    }

    pub(super) fn include_shadows(&self, content: &mut Bounds) {
        if let Some(shadows) = self.shadow_bounds {
            include_rect(content, shadows);
        }
    }

    fn shadow(&mut self, id: &str, surface: Rect, radius: f64) {
        let mut depth = Group::new(SceneRole::Depth, Some(id));
        for layer in self.shadows {
            let mut fill = solid(layer.color);
            fill.alpha *= layer.opacity;
            if fill.alpha > 0.0 {
                let shifted = surface + Vec2::new(layer.dx, layer.dy);
                depth.rect(shifted, radius, Some(fill), None);
                self.shadow_bounds = Some(
                    self.shadow_bounds
                        .map_or(shifted, |rect| rect.union(shifted)),
                );
            }
        }
        if !depth.items.is_empty() {
            self.depth.push(depth);
        }
    }

    fn visit<T>(
        self,
        model: &ErDiagramModel,
        diagram_id: SvgId<'_>,
        visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgId<'_>) -> Result<T>,
    ) -> Result<T> {
        let groups: Vec<_> = self.depth.iter().chain(&self.groups).collect();
        let mut stacks = HashMap::new();
        for text in groups
            .iter()
            .flat_map(|group| &group.items)
            .filter_map(|item| match item {
                Item::Text(text) => Some(text),
                _ => None,
            })
        {
            if let std::collections::hash_map::Entry::Vacant(entry) =
                stacks.entry(text.family.as_str())
            {
                let stack = parse_css_font_stack(&text.family)
                    .ok_or_else(|| unsupported("er-font-family"))?;
                entry.insert(stack);
            }
        }
        let families: HashMap<_, Vec<_>> = stacks
            .iter()
            .map(|(key, stack)| {
                (
                    *key,
                    stack
                        .resolved_families()
                        .map(|(name, generic)| {
                            generic.map_or(SceneFontFamily::Named(name), SceneFontFamily::Generic)
                        })
                        .collect(),
                )
            })
            .collect();
        let items: Vec<Vec<_>> = groups
            .iter()
            .map(|group| {
                group
                    .items
                    .iter()
                    .map(|item| match item {
                        Item::Rect(rect) => SceneItem::Rect(*rect),
                        Item::Path(path) => path.borrow(),
                        Item::Text(text) => SceneItem::Text(SceneText {
                            text: &text.text,
                            position: text.position,
                            dy: 0.0,
                            anchor: text.anchor,
                            baseline: text.baseline,
                            reserved_bounds: None,
                            style: SceneTextStyle {
                                families: &families[text.family.as_str()],
                                size: text.size,
                                weight: text.weight,
                                style: text.style,
                                fill: text.color,
                            },
                        }),
                    })
                    .collect()
            })
            .collect();
        let scene_groups: Vec<_> = groups
            .into_iter()
            .zip(&items)
            .map(|(group, items)| SceneGroup {
                id: group.id.as_deref().and_then(SvgId::new),
                role: group.role,
                effects: group.effects.as_ref(),
                interaction: None,
                items,
            })
            .collect();
        let parts: Vec<Vec<_>> = self
            .markers
            .iter()
            .map(|marker| {
                marker
                    .parts
                    .iter()
                    .map(|(commands, paint)| SceneMarkerPart {
                        commands,
                        paint: *paint,
                    })
                    .collect()
            })
            .collect();
        let markers: Vec<_> = self
            .markers
            .iter()
            .zip(&parts)
            .map(|(marker, parts)| SceneMarker {
                view_box: None,
                reference: marker.reference,
                width: marker.width,
                height: marker.height,
                units: marker.units,
                orient: SceneMarkerOrient::Auto,
                round_stroke: false,
                commands: parts[0].commands,
                paint: parts[0].paint,
                extra_parts: &parts[1..],
                overflow_visible: Some(false),
            })
            .collect();
        let scene = PaintScene {
            viewport: self
                .viewport
                .ok_or_else(|| invalid("missing ER compact viewport"))?,
            metadata: SceneMetadata {
                title: model.acc_title.as_deref(),
                description: model.acc_descr.as_deref(),
            },
            markers: &markers,
            groups: &scene_groups,
        };
        visit(&scene, SceneEdgeLayers::default(), diagram_id)
    }
}

pub(super) struct EdgePaint<'a> {
    pub id: &'a str,
    pub d: &'a str,
    pub is_dashed: bool,
    pub marker_paint: CardinalityPaint,
    pub binding: &'a ErCssBinding,
    pub markers: [Option<&'a str>; 2],
    pub marker_inks: [Option<(&'a str, Option<Color>)>; 2],
    pub marker_background: &'a str,
    pub shaft_ink: Option<(&'a str, Option<Color>)>,
    pub cutout: Option<(Rect, [Option<Circle>; 2])>,
    pub caption: Option<(Rect, Vec<Rect>, bool)>,
    pub prepared_caption_cutouts: Option<&'a cutout::CaptionCutouts>,
}

impl Collector<'_> {
    pub(super) fn edge(&mut self, prepared: EdgePaint<'_>) -> Result<()> {
        self.meter.charge_emit_work(1 + prepared.d.len())?;
        if prepared.d.is_empty() {
            return Ok(());
        }
        let path = BezPath::from_svg(prepared.d)
            .map_err(|_| invalid("invalid prepared ER relationship path"))?;
        let commands = path_commands(&path);
        let width = prepared.marker_paint.shaft_width;
        let (foreground, outline) = prepared
            .shaft_ink
            .unwrap_or((&prepared.binding.line_color, None));
        let mut stroke = SceneStroke::new(ink(foreground)?, width);
        stroke.dash = prepared.is_dashed.then_some(if prepared.marker_paint.neo {
            [2.0, 2.0]
        } else {
            [8.0, 8.0]
        });
        let mut markers = [None; 2];
        if width > 0.0 {
            for ((marker, name), adapted) in markers
                .iter_mut()
                .zip(prepared.markers)
                .zip(prepared.marker_inks)
            {
                if let Some(name) = name {
                    let (color, casing, background) = match adapted {
                        Some((color, casing)) => (color, casing, "none"),
                        None => (
                            prepared.binding.line_color.as_str(),
                            None,
                            prepared.marker_background,
                        ),
                    };
                    *marker = Some(self.marker(
                        name,
                        color,
                        casing,
                        background,
                        prepared.marker_paint,
                    )?);
                }
            }
        }
        let (frame, circles) = prepared.cutout.map_or(
            (
                path.bounding_box().inflate(width + 1.0, width + 1.0),
                Vec::new(),
            ),
            |(frame, circles)| {
                (
                    frame,
                    circles
                        .into_iter()
                        .flatten()
                        .map(|circle| SceneClipCircle {
                            center: [circle.center.x, circle.center.y],
                            radius: circle.radius,
                        })
                        .collect(),
                )
            },
        );
        let caption = if let Some(captions) = prepared.prepared_caption_cutouts {
            let outset = width / 2.0 + outline.map_or(0.0, |_| CASING_OUTSET);
            let holes = captions.segment_holes(path.segments(), outset, self.meter)?;
            let axes = marker_axes(edge_path::shaft_contacts(path.segments()));
            self.meter.charge_emit_work(holes.len().saturating_mul(2))?;
            let separate = (0..2).any(|index| {
                prepared.markers[index]
                    .zip(axes[index])
                    .and_then(|(marker, axis)| {
                        prepared.marker_paint.bounds(marker, axis, CASING_OUTSET)
                    })
                    .is_some_and(|marker| holes.iter().any(|hole| hole.overlaps(marker)))
            });
            Some((frame, holes, separate))
        } else {
            prepared.caption
        };
        let (frame, holes, separate) = caption
            .map_or((frame, Vec::new(), false), |(caption, holes, separate)| {
                (frame.union(caption.inflate(1.0, 1.0)), holes, separate)
            });
        let window = (!holes.is_empty() || !circles.is_empty()).then_some(Window {
            frame,
            holes,
            circles,
        });
        let mut group = Group::new(SceneRole::Edge, Some(prepared.id));
        if let Some(outline) = outline {
            let casing = SceneStroke {
                color: solid(outline),
                width: width + 2.0 * CASING_OUTSET,
                line_join: SceneLineJoin::Round,
                ..stroke
            };
            group.items.push(Item::Path(OwnedPath {
                commands: commands.clone(),
                paint: ScenePaint {
                    fill: None,
                    stroke: Some(casing),
                },
                markers: [None; 2],
                window: window.clone(),
            }));
        }
        let carrier = separate && markers.iter().any(Option::is_some);
        let carrier_window = if carrier {
            window
                .as_ref()
                .filter(|window| !window.circles.is_empty())
                .map(|window| Window {
                    frame,
                    holes: Vec::new(),
                    circles: window.circles.clone(),
                })
        } else {
            None
        };
        group.items.push(Item::Path(OwnedPath {
            commands: commands.clone(),
            paint: ScenePaint {
                fill: None,
                stroke: Some(stroke),
            },
            markers: if carrier { [None; 2] } else { markers },
            window,
        }));
        if carrier {
            stroke.color.alpha = 0.0;
            group.items.push(Item::Path(OwnedPath {
                commands,
                paint: ScenePaint {
                    fill: None,
                    stroke: Some(stroke),
                },
                markers,
                window: carrier_window,
            }));
        }
        self.groups.push(group);
        Ok(())
    }

    fn marker(
        &mut self,
        name: &str,
        color: &str,
        casing: Option<Color>,
        background: &str,
        settings: CardinalityPaint,
    ) -> Result<SceneMarkerRef> {
        let key = (
            name.to_owned(),
            color.to_owned(),
            casing.map(Color::channels),
            background.to_owned(),
        );
        if let Some(marker) = self.marker_indices.get(&key) {
            return Ok(*marker);
        }
        let glyph = cardinality_glyph(name, settings.canonical)
            .ok_or_else(|| unsupported("er-cardinality-marker"))?;
        let reference = [f64::from(glyph.ref_x), f64::from(glyph.ref_y)];
        let path = BezPath::from_svg(glyph.path(settings.canonical))
            .map_err(|_| invalid("invalid ER cardinality path"))?;
        let commands = path_commands(&path);
        let circle = glyph.circle_center(settings.neo).map(|center| {
            let radius = f64::from(CIRCLE_RADIUS);
            let left = [center - radius, reference[1]];
            let right = [center + radius, reference[1]];
            let arc = |end| ScenePathCommand::ArcTo {
                radii: [radius; 2],
                x_axis_rotation_deg: 0.0,
                large_arc: false,
                clockwise: true,
                end,
            };
            vec![
                ScenePathCommand::MoveTo(left),
                arc(right),
                arc(left),
                ScenePathCommand::Close,
            ]
        });
        let mut parts = Vec::new();
        let mut push = |fill, stroke: SceneStroke| {
            if let Some(circle) = &circle {
                parts.push((
                    circle.clone(),
                    ScenePaint {
                        fill,
                        stroke: Some(stroke),
                    },
                ));
            }
            let paint = ScenePaint {
                fill: None,
                stroke: Some(stroke),
            };
            if stroke.color.alpha == 1.0 {
                parts.extend(
                    commands
                        .chunk_by(|_, next| !matches!(next, ScenePathCommand::MoveTo(_)))
                        .map(|part| (part.to_vec(), paint)),
                );
            } else {
                parts.push((commands.clone(), paint));
            }
        };
        if let Some(casing) = casing {
            push(
                None,
                SceneStroke::new(
                    solid(casing),
                    settings.marker_stroke_width() + 2.0 * CASING_OUTSET / settings.scale(),
                ),
            );
        }
        push(
            paint(background)?,
            SceneStroke::new(ink(color)?, settings.marker_stroke_width()),
        );
        let index = SceneMarkerRef(self.markers.len());
        self.markers.push(Marker {
            reference,
            width: f64::from(glyph.width),
            height: f64::from(glyph.height),
            units: if settings.canonical || settings.neo {
                SceneMarkerUnits::UserSpaceOnUse
            } else {
                SceneMarkerUnits::StrokeWidth
            },
            parts,
        });
        self.marker_indices.insert(key, index);
        Ok(index)
    }
}

struct LabelPaint<'a> {
    position: [f64; 2],
    style: &'a TextStyle,
    fallback_family: &'a str,
    fill: SceneColor,
    anchor: SceneTextAnchor,
    baseline: SceneTextBaseline,
    step: f64,
}

impl LabelPaint<'_> {
    fn rows(self, group: &mut Group, rows: impl IntoIterator<Item = String>) {
        let family = self
            .style
            .font_family
            .as_deref()
            .unwrap_or(self.fallback_family);
        let weight = self
            .style
            .font_weight
            .as_deref()
            .and_then(|weight| resolve_css_font_weight(weight, 400));
        let font_style = match self.style.font_style.as_deref() {
            Some("italic") => FontStyle::Italic,
            Some("oblique") => FontStyle::Oblique,
            _ => FontStyle::Normal,
        };
        for (index, row) in rows.into_iter().enumerate() {
            if !row.is_empty() {
                group.items.push(Item::Text(OwnedText {
                    text: row,
                    family: family.to_owned(),
                    size: self.style.font_size,
                    weight,
                    style: font_style,
                    color: self.fill,
                    position: [
                        self.position[0],
                        self.position[1] + index as f64 * self.step,
                    ],
                    anchor: self.anchor,
                    baseline: self.baseline,
                }));
            }
        }
    }
}

fn admit_text(source: &str, meter: &OperationWorkMeter) -> Result<()> {
    meter.charge_emit_work(1 + source.len())?;
    if source.contains("$$") || source.contains("\\(") || source.contains("\\[") {
        return Err(unsupported("er-math-label"));
    }
    let mut rest = source;
    while let Some((_, after)) = rest.split_once('<') {
        rest = after;
        let Some(first) = after.as_bytes().first() else {
            break;
        };
        if first.is_ascii_alphabetic() || matches!(*first, b'/' | b'!') {
            let tag = after.split_once('>').map_or(after, |(tag, _)| tag);
            if !tag.trim_end_matches('/').trim().eq_ignore_ascii_case("br") {
                return Err(unsupported("er-rich-html-label"));
            }
        }
    }
    Ok(())
}

fn plain_xhtml(fragment: &str) -> Result<String> {
    let mut rest = fragment;
    while let Some((_, tail)) = rest.split_once('<') {
        let Some((tag, tail)) = tail.split_once('>') else {
            return Err(unsupported("er-rich-html-label"));
        };
        if !matches!(tag, "p" | "/p" | "br/" | "br /") {
            return Err(unsupported("er-rich-text-label"));
        }
        rest = tail;
    }
    let fragment = fragment.replace("<br/>", "\n").replace("<br />", "\n");
    if fragment.matches("<p>").count() > 1 {
        return Err(unsupported("er-rich-text-label"));
    }
    text::mermaid_xhtml_label_text_content(&fragment)
        .ok_or_else(|| unsupported("er-rich-html-label"))
}

fn wrapped_markdown(
    source: &str,
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
    max_width: Option<f64>,
) -> Vec<String> {
    text::mermaid_markdown_to_wrapped_word_lines(
        measurer,
        source,
        style,
        max_width,
        text::WrapMode::SvgLike,
    )
    .iter()
    .map(|row| markdown_row(row))
    .collect()
}

fn wrapped_html_text(
    source: &str,
    measurer: &dyn TextMeasurer,
    style: &TextStyle,
    max_width: Option<f64>,
    meter: &OperationWorkMeter,
) -> Result<Vec<String>> {
    let mut rows = Vec::new();
    for line in source.split('\n') {
        if line.is_empty() {
            rows.push(String::new());
            continue;
        }
        let layout = text::try_measure_wrapped_text(
            line,
            style,
            max_width,
            text::WrapMode::HtmlLike,
            0.0,
            |row, style| -> Result<f64> {
                meter.charge_emit_work(row.len() + 1)?;
                Ok(measurer.measure_html_line_width_px(row, style))
            },
        )?;
        rows.extend(layout.lines);
    }
    Ok(rows)
}

fn markdown_row(row: &[(String, text::inline_html::MermaidMarkdownWordType)]) -> String {
    row.iter()
        .map(|(word, _)| SvgTextEntityMode::CreateTextSource.visible_word(word))
        .collect::<Vec<_>>()
        .join(" ")
}

fn opacity(source: Option<&ErEntitySourceStyle>, property: &str) -> Result<f64> {
    source
        .and_then(|source| source.rect_value(property))
        .map_or(Ok(1.0), |value| {
            literal_opacity(value).ok_or_else(|| unsupported("er-opacity"))
        })
}

fn with_opacity(mut color: SceneColor, opacity: f64) -> SceneColor {
    color.alpha *= opacity;
    color
}

fn stroke(
    source: Option<&ErEntitySourceStyle>,
    value: &str,
    width: &str,
) -> Result<Option<SceneStroke>> {
    let width = source
        .and_then(|source| source.rect_value("stroke-width"))
        .unwrap_or(width);
    let width = parse_css_absolute_length_px(width)
        .or_else(|| width.parse().ok())
        .filter(|width| *width >= 0.0 && width.is_finite())
        .ok_or_else(|| unsupported("er-stroke-width"))?;
    let opacity = opacity(source, "stroke-opacity")?;
    Ok(paint(value)?.map(|color| SceneStroke::new(with_opacity(color, opacity), width)))
}

fn admit_style(source: Option<&ErEntitySourceStyle>) -> Result<Option<SceneGroupEffects>> {
    if source.is_some_and(ErEntitySourceStyle::has_unsupported_scene_style) {
        return Err(unsupported("er-source-style"));
    }
    let opacity = opacity(source, "opacity")?;
    Ok((opacity != 1.0).then_some(SceneGroupEffects {
        opacity: Some(opacity),
        ..Default::default()
    }))
}

pub(super) struct EntityPaint<'a> {
    pub id: &'a str,
    pub rect: Rect,
    pub center: [f64; 2],
    pub radius: f64,
    pub measure: &'a ErEntityMeasure,
    pub source_style: &'a ErEntitySourceStyle,
    pub title_ink: Option<&'a str>,
    pub color_index: Option<usize>,
    pub binding: &'a ErCssBinding,
    pub measurer: &'a dyn TextMeasurer,
    pub has_attributes: bool,
}

impl Collector<'_> {
    pub(super) fn entity(&mut self, prepared: EntityPaint<'_>) -> Result<()> {
        let EntityPaint {
            id,
            rect,
            center: [cx, cy],
            radius,
            measure,
            source_style,
            title_ink,
            color_index,
            binding,
            measurer,
            has_attributes,
        } = prepared;
        let source = Some(source_style);
        let mut group = Group::new(SceneRole::Node, Some(id));
        group.effects = admit_style(source)?;
        let shift = Vec2::new(cx, cy);
        let outer = rect + shift;
        self.shadow(id, outer, radius);
        let native = binding.native.as_ref();
        let visual = source_style.visual();
        let palette = color_index
            .and_then(|index| super::super::stylesheet::er_redux_palette(binding, index));
        let fill_value = source_style
            .fill()
            .or(palette.and_then(|(_, fill)| fill))
            .unwrap_or(&visual.box_fill);
        let border = source_style
            .stroke()
            .or(palette
                .map(|(border, _)| border)
                .filter(|border| !border.is_empty()))
            .unwrap_or(&visual.box_stroke);
        let width = native.map_or_else(
            || visual.stroke_width_attr.clone(),
            |style| style.border_width.to_string(),
        );
        let border_stroke = stroke(source, border, &width)?;
        let fill_alpha = opacity(source, "fill-opacity")?;
        let fill =
            |value| Ok::<_, Error>(paint(value)?.map(|color| with_opacity(color, fill_alpha)));
        let title_fill = title_ink
            .or(source_style.text_value("color"))
            .or(source_style.text_value("fill"))
            .or(native
                .filter(|_| source_style.fill().is_none())
                .map(|style| style.heading_ink.as_str()))
            .unwrap_or(&binding.node_text_color);
        let settings = &binding.render_settings;
        let style = source_style.text_style(&settings.label_style, settings.font_size);
        if !has_attributes {
            group.rect(outer, radius, fill(fill_value)?, border_stroke);
            let label_height = measure.unformatted_label_metrics.height.max(0.0);
            self.box_label(
                &mut group,
                &measure.label,
                measurer,
                LabelPaint {
                    position: [cx, cy - label_height / 2.0],
                    style: &style,
                    fallback_family: &settings.font_family,
                    fill: ink(title_fill)?,
                    anchor: SceneTextAnchor::Middle,
                    baseline: SceneTextBaseline::Alphabetic,
                    step: style.font_size * 1.1,
                },
                measure.label_html_width,
            )?;
        } else {
            let table = TableGeometry::new(rect, measure, settings.entity_measurement);
            if visual.rows.len() != measure.rows.len() {
                return Err(invalid("ER prepared entity row count mismatch"));
            }
            group_band(
                &mut group,
                outer,
                radius,
                outer.y0,
                table.sep_y + cy,
                fill(fill_value)?,
            );
            let owns_row = |index: usize| {
                native.is_some() || !index.is_multiple_of(2) || binding.source_fill_owns_odd_rows()
            };
            let mut y = table.sep_y;
            let mut dividers = BezPath::new();
            dividers.move_to((outer.x0, y + cy));
            dividers.line_to((outer.x1, y + cy));
            for (index, (row, visual)) in measure.rows.iter().zip(&visual.rows).enumerate() {
                let next = y + row.height.max(1.0) + table.row_extra_height;
                let row_fill = if native.is_some() || visual.has_fill {
                    visual.fill.as_str()
                } else {
                    fill_value
                };
                let row_fill = if owns_row(index) {
                    source_style.fill().unwrap_or(row_fill)
                } else {
                    row_fill
                };
                group_band(
                    &mut group,
                    outer,
                    radius,
                    y + cy,
                    next + cy,
                    fill(row_fill)?,
                );
                if native.is_none() && index + 1 < measure.rows.len() {
                    dividers.move_to((outer.x0, next + cy));
                    dividers.line_to((outer.x1, next + cy));
                }
                y = next;
            }
            group.rect(outer, radius, None, border_stroke);
            for x in table.divider_xs.into_iter().flatten() {
                dividers.move_to((x + cx, table.sep_y + cy));
                dividers.line_to((x + cx, outer.y1));
            }
            let divider_ink = native.map_or(border, |style| {
                source_style.stroke().unwrap_or(&style.guide)
            });
            let divider_ink = merman_render_core::theme_svg::contrast::divider_ink(
                divider_ink,
                source_style
                    .opaque_fill()
                    .filter(|_| source_style.stroke().is_none() && native.is_some()),
            );
            group.path(&dividers, None, stroke(source, &divider_ink, &width)?);
            self.box_label(
                &mut group,
                &measure.label,
                measurer,
                LabelPaint {
                    position: [table.name_position[0] + cx, table.name_position[1] + cy],
                    style: &style,
                    fallback_family: &settings.font_family,
                    fill: ink(title_fill)?,
                    anchor: SceneTextAnchor::Start,
                    baseline: SceneTextBaseline::Alphabetic,
                    step: style.font_size * 1.1,
                },
                measure.label_html_width,
            )?;
            let body_ink = source_style
                .text_value("color")
                .or(source_style.text_value("fill"))
                .unwrap_or(&binding.node_text_color);
            let type_style = native.map(|native| {
                let mut inherited = settings.label_style.clone();
                inherited.font_family = Some(native.code_family.clone());
                source_style.text_style(&inherited, settings.font_size)
            });
            let mut y = table.sep_y;
            for (index, (row, row_visual)) in measure.rows.iter().zip(&visual.rows).enumerate() {
                let body_ink = if owns_row(index) || !row_visual.has_fill {
                    title_ink.unwrap_or(body_ink)
                } else {
                    body_ink
                };
                for (column, label) in [
                    &row.type_label,
                    &row.name_label,
                    &row.key_label,
                    &row.comment_label,
                ]
                .into_iter()
                .enumerate()
                {
                    let style = if column == 0 {
                        type_style.as_ref().unwrap_or(&style)
                    } else {
                        &style
                    };
                    self.box_label(
                        &mut group,
                        label,
                        measurer,
                        LabelPaint {
                            position: [table.cell_lefts[column] + cx, y + table.cell_offset_y + cy],
                            style,
                            fallback_family: &settings.font_family,
                            fill: ink(body_ink)?,
                            anchor: SceneTextAnchor::Start,
                            baseline: SceneTextBaseline::Alphabetic,
                            step: style.font_size * 1.1,
                        },
                        row.cell_widths[column],
                    )?;
                }
                y += row.height.max(1.0) + table.row_extra_height;
            }
        }
        self.groups.push(group);
        Ok(())
    }

    fn box_label(
        &self,
        group: &mut Group,
        label: &ErBoxLabel,
        measurer: &dyn TextMeasurer,
        mut label_paint: LabelPaint<'_>,
        width: f64,
    ) -> Result<()> {
        admit_text(label.markdown_input(), self.meter)?;
        let rows = if let Some(rows) = &label.svg_rows {
            plain_xhtml(label.xhtml_fragment())?;
            label_paint.position[1] += label_paint.style.font_size;
            rows.clone()
        } else {
            let plain = plain_xhtml(label.xhtml_fragment())?;
            label_paint.position[1] += label_paint.style.font_size;
            let max_width = label
                .html_layout()
                .filter(|layout| layout.break_spaces)
                .map(|layout| (layout.width_budget as f64).max(width));
            label_paint.step = label_paint.style.font_size * 1.5;
            wrapped_html_text(&plain, measurer, label_paint.style, max_width, self.meter)?
        };
        label_paint.rows(group, rows);
        Ok(())
    }
}

fn group_band(
    group: &mut Group,
    frame: Rect,
    radius: f64,
    top: f64,
    bottom: f64,
    fill: Option<SceneColor>,
) {
    let top = top.max(frame.y0);
    let bottom = bottom.min(frame.y1);
    if fill.is_none() || bottom <= top {
        return;
    }
    let radius = radius.min(frame.width().min(frame.height()) / 2.0);
    if radius == 0.0 || top >= frame.y0 + radius && bottom <= frame.y1 - radius {
        group.rect(Rect::new(frame.x0, top, frame.x1, bottom), 0.0, fill, None);
        return;
    }
    let inset = |y: f64| {
        let delta = (frame.y0 + radius - y)
            .max(y - (frame.y1 - radius))
            .max(0.0);
        radius - (radius * radius - delta * delta).max(0.0).sqrt()
    };
    let mut right = vec![top];
    right.extend(
        [frame.y0 + radius, frame.y1 - radius]
            .into_iter()
            .filter(|y| *y > top && *y < bottom),
    );
    right.push(bottom);
    right.dedup();
    let mut commands = vec![
        ScenePathCommand::MoveTo([frame.x0 + inset(top), top]),
        ScenePathCommand::LineTo([frame.x1 - inset(top), top]),
    ];
    let mut side = |rows: &[f64], right: bool| {
        for pair in rows.windows(2) {
            let end = [
                if right {
                    frame.x1 - inset(pair[1])
                } else {
                    frame.x0 + inset(pair[1])
                },
                pair[1],
            ];
            let midpoint = (pair[0] + pair[1]) / 2.0;
            commands.push(
                if midpoint < frame.y0 + radius || midpoint > frame.y1 - radius {
                    ScenePathCommand::ArcTo {
                        radii: [radius, radius],
                        x_axis_rotation_deg: 0.0,
                        large_arc: false,
                        clockwise: true,
                        end,
                    }
                } else {
                    ScenePathCommand::LineTo(end)
                },
            );
        }
    };
    side(&right, true);
    commands.push(ScenePathCommand::LineTo([frame.x0 + inset(bottom), bottom]));
    right.reverse();
    for pair in right.windows(2) {
        let end = [frame.x0 + inset(pair[1]), pair[1]];
        let midpoint = (pair[0] + pair[1]) / 2.0;
        commands.push(
            if midpoint < frame.y0 + radius || midpoint > frame.y1 - radius {
                ScenePathCommand::ArcTo {
                    radii: [radius, radius],
                    x_axis_rotation_deg: 0.0,
                    large_arc: false,
                    clockwise: true,
                    end,
                }
            } else {
                ScenePathCommand::LineTo(end)
            },
        );
    }
    commands.push(ScenePathCommand::Close);
    group.items.push(Item::Path(OwnedPath::new(
        commands,
        ScenePaint { fill, stroke: None },
    )));
}

pub(super) struct RelationshipLabelPaint<'a> {
    pub id: &'a str,
    pub source: &'a str,
    pub bounds: Rect,
    pub svg: Option<&'a super::super::labels::ErPreparedSvgRelationshipLabel>,
    pub binding: &'a ErCssBinding,
    pub config: &'a PresentationConfig,
    pub measurer: &'a dyn TextMeasurer,
    pub surface: Option<&'a str>,
    #[cfg(feature = "layout-shoal")]
    pub automatic_caption: Option<TransparentCanvasCaption>,
}

impl Collector<'_> {
    pub(super) fn relationship_label(&mut self, label: RelationshipLabelPaint<'_>) -> Result<()> {
        admit_text(label.source, self.meter)?;
        if label.source.trim().is_empty() {
            return Ok(());
        }
        let settings = &label.binding.render_settings;
        let style = TextStyle {
            font_size: 14.0,
            ..settings.label_style.clone()
        };
        let center = label.bounds.center();
        let mut group = Group::new(SceneRole::EdgeLabel, Some(label.id));
        #[cfg(feature = "layout-shoal")]
        if let Some(plate) = label
            .automatic_caption
            .and_then(|caption| caption.prepare(label.bounds))
        {
            group.rect(
                plate.bounds,
                plate.radius,
                Some(with_opacity(solid(plate.fill), plate.fill_opacity)),
                plate
                    .stroke
                    .map(|(color, width)| SceneStroke::new(solid(color), width)),
            );
        }
        let (rows, first_baseline) = if let Some(svg) = label.svg {
            plain_xhtml(&text::mermaid_markdown_to_xhtml_label_fragment(
                label.source,
                true,
            ))?;
            let offset = Vec2::new(
                center.x - (svg.ink_bounds.min_x + svg.ink_bounds.max_x) / 2.0,
                center.y - (svg.ink_bounds.min_y + svg.ink_bounds.max_y) / 2.0,
            );
            let surface = label
                .surface
                .unwrap_or(&label.binding.edge_label_background);
            if let Some(background) = &svg.background_bounds {
                group.rect(
                    Rect::new(
                        background.min_x,
                        background.min_y,
                        background.max_x,
                        background.max_y,
                    ) + offset,
                    0.0,
                    paint(surface)?,
                    None,
                );
            }
            (
                svg.word_lines.iter().map(|row| markdown_row(row)).collect(),
                offset.y + style.font_size,
            )
        } else {
            let auto_wrap = label.config.get_bool("markdownAutoWrap").unwrap_or(true);
            let fragment = text::mermaid_markdown_to_xhtml_label_fragment(label.source, auto_wrap);
            let plain = plain_xhtml(&fragment)?;
            let max_width = auto_wrap.then_some(text::MERMAID_CREATE_TEXT_DEFAULT_WIDTH_PX);
            let surface = label
                .surface
                .or(label.binding.label_background.as_deref().ok())
                .unwrap_or(&label.binding.edge_label_background);
            if label.bounds.width() > 0.0 && label.bounds.height() > 0.0 {
                group.rect(label.bounds, 0.0, paint(surface)?, None);
            }
            (
                wrapped_html_text(&plain, label.measurer, &style, max_width, self.meter)?,
                label.bounds.y0 + style.font_size,
            )
        };
        LabelPaint {
            position: [center.x, first_baseline],
            style: &style,
            fallback_family: &settings.font_family,
            fill: ink(&label.binding.text_color)?,
            anchor: SceneTextAnchor::Middle,
            baseline: SceneTextBaseline::Alphabetic,
            step: style.font_size * if label.svg.is_some() { 1.1 } else { 1.5 },
        }
        .rows(&mut group, rows);
        self.groups.push(group);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn label_rect(
        &mut self,
        edge: &LayoutEdge,
        id: &str,
        source: &str,
        prepared: Option<&ErPreparedRelationshipLabel>,
        context: ErSubgraphRenderContext<'_>,
        config: &PresentationConfig,
        grid: bool,
    ) -> Result<()> {
        admit_text(source, self.meter)?;
        if source.trim().is_empty() {
            return Ok(());
        }
        let (Some(label), Some(prepared)) = (&edge.label, prepared) else {
            return Err(invalid("missing prepared ER relationship labelRect"));
        };
        let binding = context.theme.css_binding();
        let settings = &binding.render_settings;
        let style = TextStyle {
            font_size: 14.0,
            ..settings.label_style.clone()
        };
        let wrap_width = ErConfigView::new(config).swimlane_relationship_wrapping_width();
        let fragment = prepared.xhtml_fragment();
        let (rows, bbox_top) = if fragment.is_empty() {
            let literal = text::literal_label::FlowchartSvgLabelSource::new(source);
            let rows = literal
                .wrapped_lines(context.measurer, &style, Some(wrap_width), true)
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|word| decode_svg_text_content_entities(word))
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect();
            let bbox_top = if grid {
                context
                    .measurer
                    .measure_svg_create_text_bbox_y_offset_px(literal.plain_text(), &style)
            } else {
                0.0
            };
            (rows, bbox_top)
        } else {
            (
                wrapped_html_text(
                    &plain_xhtml(fragment)?,
                    context.measurer,
                    &style,
                    Some(wrap_width),
                    self.meter,
                )?,
                0.0,
            )
        };
        let mut group = Group::new(SceneRole::EdgeLabel, Some(id));
        let center = [label.x + context.translate_x, label.y + context.translate_y];
        let rect = Rect::from_center_size((center[0], center[1]), (label.width, label.height));
        if !fragment.is_empty() && rect.width() > 0.0 && rect.height() > 0.0 {
            group.rect(rect, 0.0, paint(&binding.edge_label_background)?, None);
        }
        LabelPaint {
            position: [center[0], rect.y0 - bbox_top + style.font_size],
            style: &style,
            fallback_family: &settings.font_family,
            fill: ink(&binding.text_color)?,
            anchor: SceneTextAnchor::Middle,
            baseline: SceneTextBaseline::Alphabetic,
            step: style.font_size * if fragment.is_empty() { 1.1 } else { 1.5 },
        }
        .rows(&mut group, rows);
        self.groups.push(group);
        Ok(())
    }

    pub(super) fn clusters(
        &mut self,
        clusters: &[LayoutCluster],
        model: &ErDiagramModel,
        swimlane: Option<&ErSwimlanePaintLayout>,
        context: ErSubgraphRenderContext<'_>,
        mut relationship_ink: Option<&mut RelationshipInk<'_>>,
    ) -> Result<()> {
        let (subgraphs, lanes) = cluster_owners(model, swimlane);
        let binding = context.theme.css_binding();
        let shift = Vec2::new(context.translate_x, context.translate_y);
        for cluster in clusters {
            self.meter.charge_emit_work(1 + cluster.id.len())?;
            let subgraph = subgraphs.get(cluster.id.as_str()).copied();
            let source = subgraph
                .map(|subgraph| {
                    context
                        .theme
                        .subgraph_source_style(&subgraph.id)
                        .ok_or_else(|| invalid("missing ER subgraph style"))
                })
                .transpose()?;
            let source_fill = source.and_then(ErEntitySourceStyle::fill);
            let fill = source_fill.unwrap_or(&binding.cluster_bkg);
            let stroke_value = source
                .and_then(ErEntitySourceStyle::stroke)
                .unwrap_or(&binding.cluster_border);
            let stroke = stroke(source, stroke_value, "1")?;
            let fill_opacity = opacity(source, "fill-opacity")?;
            let color = paint(fill)?.map(|color| with_opacity(color, fill_opacity));
            let mut group = Group::new(SceneRole::Cluster, Some(&cluster.id));
            group.effects = admit_style(source)?;
            let [cx, cy] = [
                cluster.title_label.x + shift.x,
                cluster.title_label.y + shift.y,
            ];
            let (title, width, height, rotated, markdown, html) =
                if let (Some(lane), Some(swimlane)) = (lanes.get(cluster.id.as_str()), swimlane) {
                    let geometry = swimlane::lane_paint(lane, swimlane, shift);
                    if let Some(ink) = relationship_ink.as_deref_mut() {
                        ink.add_surface(geometry.body, fill, source)?;
                        ink.add_surface(geometry.title, fill, source)?;
                    }
                    group.rect(geometry.body, 0.0, color, stroke);
                    group.rect(geometry.title, 0.0, color, stroke);
                    (
                        lane.title.as_str(),
                        geometry.width,
                        lane.title_label_height.max(0.0),
                        geometry.rotated,
                        true,
                        context.swimlane_html_labels,
                    )
                } else if let Some(subgraph) = subgraph {
                    let rect = cluster_rect(cluster, context);
                    if let Some(ink) = relationship_ink.as_deref_mut() {
                        ink.add_surface(rect, fill, source)?;
                    }
                    group.rect(rect, 0.0, color, stroke);
                    (
                        subgraph.title.as_str(),
                        rect.width(),
                        cluster.title_label.height.max(0.0),
                        false,
                        subgraph.label_type != "string" && subgraph.label_type != "text",
                        context.use_html_labels,
                    )
                } else {
                    continue;
                };
            self.groups.push(group);
            admit_text(title, self.meter)?;
            let mut group = Group::new(SceneRole::Cluster, None);
            let style = source.map_or_else(
                || context.label_style.clone(),
                |source| source.text_style(context.label_style, binding.render_settings.font_size),
            );
            let title_ink = if context.uses_canonical_routes {
                source.and_then(|source| {
                    source
                        .text_value("color")
                        .or_else(|| source.adaptive_title_ink(&binding.title_color))
                })
            } else {
                None
            }
            .unwrap_or(&binding.title_color);
            let rows = if html {
                let fragment = context
                    .theme
                    .html_subgraph_label(&cluster.id)
                    .ok_or_else(|| invalid("missing prepared ER HTML cluster title"))?;
                wrapped_html_text(
                    &plain_xhtml(fragment.fragment())?,
                    context.measurer,
                    &style,
                    context.layered_titles.then_some(width),
                    self.meter,
                )?
            } else if markdown {
                plain_xhtml(&text::mermaid_markdown_to_xhtml_label_fragment(title, true))?;
                wrapped_markdown(
                    title,
                    context.measurer,
                    &style,
                    context.layered_titles.then_some(width),
                )
            } else {
                flowchart_non_markdown_svg_source_word_lines(title)
                    .iter()
                    .map(|row| {
                        row.iter()
                            .map(|word| decode_svg_text_content_entities(word))
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .collect()
            };
            let top = -height / 2.0 + style.font_size;
            let position = if rotated {
                group.effects = Some(SceneGroupEffects {
                    transform: Some(SceneGroupTransform {
                        columns: [[0.0, -1.0], [1.0, 0.0]],
                        translation: [cx, cy],
                    }),
                    ..Default::default()
                });
                [0.0, top]
            } else {
                [cx, cy + top]
            };
            LabelPaint {
                position,
                style: &style,
                fallback_family: &binding.font_family,
                fill: ink(title_ink)?,
                anchor: SceneTextAnchor::Middle,
                baseline: SceneTextBaseline::Alphabetic,
                step: style.font_size * if html { 1.5 } else { 1.1 },
            }
            .rows(&mut group, rows);
            if !group.items.is_empty() {
                self.groups.push(group);
            }
        }
        Ok(())
    }

    pub(super) fn title(
        &mut self,
        title: &str,
        at: [f64; 2],
        style: &TextStyle,
        binding: &ErCssBinding,
        max_width: Option<f64>,
        measurer: &dyn TextMeasurer,
    ) -> Result<()> {
        admit_text(title, self.meter)?;
        let mut group = Group::new(SceneRole::Annotation, None);
        let title = decode_mermaid_entities_for_render_text(title);
        let layout = text::try_measure_wrapped_text(
            &title,
            style,
            max_width,
            text::WrapMode::SvgLikeSingleRun,
            0.0,
            |row, style| -> Result<f64> {
                self.meter.charge_emit_work(row.len() + 1)?;
                let (left, right) = measurer.measure_svg_title_bbox_x(row, style);
                Ok(2.0 * left.max(right))
            },
        )?;
        let (ascent, descent) =
            layout
                .lines
                .iter()
                .fold((0.0_f64, 0.0_f64), |(ascent, descent), line| {
                    let (above, below) = text::svg_text_vertical_extents_px(
                        measurer,
                        line,
                        style,
                        text::svg_title_bbox_vertical_extents_px(style),
                    );
                    (ascent.max(above.ceil()), descent.max(below.ceil()))
                });
        LabelPaint {
            position: at,
            style,
            fallback_family: &binding.font_family,
            fill: ink(&binding.title_color)?,
            anchor: SceneTextAnchor::Middle,
            baseline: SceneTextBaseline::Alphabetic,
            step: ascent + descent,
        }
        .rows(&mut group, layout.lines);
        self.groups.push(group);
        Ok(())
    }
}
