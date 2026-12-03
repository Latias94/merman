use super::render::{
    prepare_state_paint, render_state_roots, state_diagram_title, state_render_passes,
};
use super::*;
use crate::state::{StateNativeLabelGeometry, StateNodeStylePlan};
use kurbo::{BezPath, PathEl, Point, Rect, Vec2};
use merman_model::OperationPhase;
pub(super) use merman_render_core::paint_scene::SceneRole;
use merman_render_core::{
    Error,
    config::ConfigLookup,
    paint_scene::*,
    svg_output::SvgOutputProfile,
    text::{FontStyle, GenericFontFamily, TextStyle, parse_css_font_stack},
    theme_svg::{elevation::HardShadows, marker::CanonicalMarkerSpec},
};
use merman_theme_contract::v2::{Color, Paint};

pub(super) fn unsupported(reason: &'static str) -> Error {
    Error::UnsupportedSvgOutputProfile {
        profile: SvgOutputProfile::NativeCompact,
        reason,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn with_native_compact_scene<T>(
    layout: &StateDiagramLayout,
    model: &StateSvgModel,
    label_sidecar: &crate::state::StateLabelSidecar,
    style_plan: &crate::state::StateStylePlan,
    config: &dyn ConfigLookup,
    diagram_title: Option<&str>,
    measurer: &dyn TextMeasurer,
    options: &StateSvgContext<'_>,
    #[cfg(feature = "layout-shoal")] title_cutouts: &[Rect],
    canvas_override: Option<Color>,
    textured_canvas: bool,
    include_interactions: bool,
    visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgDiagramId<'_>) -> Result<T>,
) -> Result<T> {
    options.work_meter.checkpoint(OperationPhase::Emit)?;
    let compatibility = style_plan.compatibility();
    if compatibility.is_hand_drawn()
        || compatibility.native_edge_style() == Some(merman_theme_contract::v2::EdgeStyle::Sketch)
    {
        return Err(unsupported("state-hand-drawn"));
    }
    if config
        .get("themeCSS")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|css| !css.trim().is_empty())
    {
        return Err(unsupported("state-authored-css"));
    }
    let canvas = match (canvas_override, options.native_theme) {
        (Some(color), _) => Some(color),
        (None, Some(theme)) => match &theme.roles.canvas {
            Paint::Solid(color) => Some(*color),
            _ => return Err(unsupported("state-canvas-paint")),
        },
        (None, None) => None,
    };
    if textured_canvas && canvas.is_none_or(|color| color.channels()[3] != 0) {
        return Err(unsupported("state-canvas-texture"));
    }
    if compatibility.use_gradient
        || options
            .native_theme
            .is_some_and(|theme| HardShadows::resolve(&theme.elevation).is_none())
    {
        return Err(unsupported("state-native-material"));
    }

    let svg_style_plan = style_plan.for_svg();
    let (ctx, roots) = prepare_state_paint(
        layout,
        model,
        label_sidecar,
        &svg_style_plan,
        config,
        measurer,
        options,
        #[cfg(feature = "layout-shoal")]
        title_cutouts,
    )?;
    let mut viewport = StateViewport::new(ctx.work_meter, true);
    viewport.scene = Some(StateScene {
        include_interactions,
        ..StateScene::default()
    });
    let mut scratch = StateEdgePathScratch::default();
    let mut details = StateRenderDetails::default();
    let mut out = StructuralSvg;
    for &pass in state_render_passes(&ctx) {
        render_state_roots(
            &mut out,
            &ctx,
            &roots,
            (0.0, 0.0),
            options.timing,
            &mut details,
            &mut viewport,
            &mut scratch,
            pass,
        )?;
    }
    let mut scene = viewport.scene.take().unwrap_or_default();
    let settings = crate::state::StateConfigView::new(config).render_settings(compatibility);
    let title = state_diagram_title(diagram_title);
    let title_style = style_plan.title_text_style();
    let title_size = title.map(|text| {
        let (left, right) = measurer.measure_svg_title_bbox_x(text, title_style);
        let (ascent, descent) = merman_render_core::text::svg_text_vertical_extents_px(
            measurer,
            text,
            title_style,
            merman_render_core::text::svg_title_bbox_vertical_extents_px(title_style),
        );
        merman_render_core::theme_svg::viewport::TitleExtents {
            left,
            right,
            ascent,
            descent,
        }
    });
    let (bounds, title_position) =
        viewport.finish(layout, None, title_size, settings.title_top_margin)?;
    if let Some((text, position)) = title.zip(title_position) {
        let mut items = Vec::new();
        append_text(
            &mut items,
            text.to_owned(),
            position,
            SceneTextAnchor::Middle,
            title_style,
            &compatibility.text_color,
        )?;
        scene.push(&ctx, None, SceneRole::Annotation, Vec2::ZERO, items, None)?;
    }
    let bounds = root_svg::DiagramBounds::from_extents(
        bounds.min_x,
        bounds.min_y,
        bounds.max_x,
        bounds.max_y,
        crate::state::STATE_VIEWPORT_PADDING,
    );
    let view = options
        .viewport
        .plan(
            root_svg::RootViewportSpec::mermaid(bounds, settings.use_max_width)
                .with_max_width(root_svg::RootMaxWidth::CssSixSignificant(bounds.width)),
        )?
        .view_box()
        .ok_or_else(|| Error::InvalidModel {
            message: "State viewport requires a viewBox".to_owned(),
        })?;
    scene.visit(
        SceneViewport {
            view_box: SceneBox {
                x: view.min_x,
                y: view.min_y,
                width: view.width,
                height: view.height,
            },
            width: view.width,
            height: view.height,
            canvas: canvas
                .filter(|color| color.channels()[3] != 0)
                .map(solid_color),
        },
        SceneMetadata {
            title: model.acc_title.as_deref().or(title),
            description: model.acc_descr.as_deref(),
        },
        options.diagram_id,
        visit,
    )
}

struct StructuralSvg;

impl std::fmt::Write for StructuralSvg {
    fn write_str(&mut self, _: &str) -> std::fmt::Result {
        Ok(())
    }
}

impl SvgOutput for StructuralSvg {
    fn push_str(&mut self, _: &str) {}
    fn push(&mut self, _: char) {}
    fn len(&self) -> usize {
        0
    }
    fn as_str(&self) -> &str {
        ""
    }
    fn replace_range(&mut self, _: std::ops::Range<usize>, _: &str) -> Result<()> {
        Ok(())
    }
    fn checkpoint(&mut self) -> Result<()> {
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct StateScene {
    groups: Vec<Group>,
    markers: Vec<Marker>,
    marker_slots: FxHashMap<MarkerKey, usize>,
    surface_clips: Vec<Option<SceneSurfaceClip>>,
    include_interactions: bool,
}

struct Group {
    id: Option<String>,
    role: SceneRole,
    effects: SceneGroupEffects,
    interaction: Option<Interaction>,
    items: Vec<Item>,
}

struct Interaction {
    owner: String,
    href: Option<String>,
    target: Option<&'static str>,
    tooltip: Option<String>,
}

pub(super) enum Item {
    Rect(SceneRect),
    Circle(SceneCircle),
    Path(PathPaint),
    Text(TextPaint),
}

pub(super) struct PathPaint {
    commands: Vec<ScenePathCommand>,
    paint: ScenePaint,
    marker: Option<SceneMarkerRef>,
    window: Option<TransitionWindow>,
    contrast_pass: Option<SceneEdgeLayer>,
}

pub(super) type TransitionWindow = (Rect, Vec<Rect>, bool);

pub(super) struct TextPaint {
    text: String,
    position: [f64; 2],
    anchor: SceneTextAnchor,
    font: Vec<(String, Option<GenericFontFamily>)>,
    size: f64,
    weight: Option<u16>,
    style: FontStyle,
    fill: SceneColor,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct MarkerKey {
    neo: bool,
    color: [u8; 4],
    casing: Option<[u8; 4]>,
}

struct Marker {
    spec: SceneMarker<'static>,
    body: Vec<ScenePathCommand>,
    foreground: Option<(Vec<ScenePathCommand>, ScenePaint)>,
}

impl StateScene {
    pub(super) fn push(
        &mut self,
        ctx: &StateRenderCtx<'_>,
        id: Option<&str>,
        role: SceneRole,
        origin: Vec2,
        items: Vec<Item>,
        clip: Option<Rect>,
    ) -> Result<()> {
        if items.is_empty() {
            return Ok(());
        }
        ctx.work_meter.charge_emit_work(1 + items.len())?;
        self.groups
            .try_reserve(1)
            .map_err(|_| crate::state::containment::allocation_failed())?;
        let interaction =
            if self.include_interactions && matches!(role, SceneRole::Node | SceneRole::Note) {
                id.and_then(|id| state_interaction(ctx, id))
            } else {
                None
            };
        self.groups.push(Group {
            id: id.map(merman_render_core::svg_css::sanitize_svg_id),
            role,
            effects: SceneGroupEffects {
                transform: (origin != Vec2::ZERO).then_some(SceneGroupTransform {
                    columns: [[1.0, 0.0], [0.0, 1.0]],
                    translation: [origin.x, origin.y],
                }),
                opacity: None,
                clip: clip.map(scene_box),
            },
            interaction,
            items,
        });
        Ok(())
    }

    fn visit<T>(
        &self,
        viewport: SceneViewport,
        metadata: SceneMetadata<'_>,
        diagram_id: SvgDiagramId<'_>,
        visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgDiagramId<'_>) -> Result<T>,
    ) -> Result<T> {
        let fonts = self
            .groups
            .iter()
            .map(|group| {
                group
                    .items
                    .iter()
                    .map(|item| match item {
                        Item::Text(text) => text
                            .font
                            .iter()
                            .map(|(name, generic)| {
                                generic
                                    .map_or(SceneFontFamily::Named(name), SceneFontFamily::Generic)
                            })
                            .collect::<Vec<_>>(),
                        _ => Vec::new(),
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let items = self
            .groups
            .iter()
            .zip(&fonts)
            .map(|(group, fonts)| {
                group
                    .items
                    .iter()
                    .zip(fonts)
                    .map(|(item, fonts)| item.borrowed(fonts))
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let interactions = self
            .groups
            .iter()
            .map(|group| {
                group
                    .interaction
                    .as_ref()
                    .map(|interaction| SceneInteraction {
                        owner_id: &interaction.owner,
                        href: interaction.href.as_deref(),
                        target: interaction.target,
                        tooltip: interaction.tooltip.as_deref(),
                    })
            })
            .collect::<Vec<_>>();
        let groups = self
            .groups
            .iter()
            .zip(&items)
            .zip(&interactions)
            .map(|((group, items), interaction)| SceneGroup {
                id: group.id.as_deref().and_then(SvgDiagramId::new),
                role: group.role,
                effects: Some(&group.effects),
                interaction: interaction.as_ref(),
                items,
            })
            .collect::<Vec<_>>();
        let parts = self
            .markers
            .iter()
            .map(|marker| {
                marker
                    .foreground
                    .as_ref()
                    .map(|(commands, paint)| SceneMarkerPart {
                        commands,
                        paint: *paint,
                    })
                    .into_iter()
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let markers = self
            .markers
            .iter()
            .zip(&parts)
            .map(|(marker, parts)| SceneMarker {
                commands: if marker.body.is_empty() {
                    marker.spec.commands
                } else {
                    &marker.body
                },
                extra_parts: parts,
                ..marker.spec
            })
            .collect::<Vec<_>>();
        let layer_rows = if self.surface_clips.is_empty() {
            Vec::new()
        } else {
            self.groups
                .iter()
                .filter(|group| matches!(group.role, SceneRole::Edge))
                .flat_map(|group| &group.items)
                .map(|item| match item {
                    Item::Path(path) => path.contrast_pass.as_slice(),
                    _ => &[],
                })
                .collect::<Vec<_>>()
        };
        visit(
            &PaintScene {
                viewport,
                metadata,
                markers: &markers,
                groups: &groups,
            },
            SceneEdgeLayers {
                clips: &self.surface_clips,
                paths: &layer_rows,
            },
            diagram_id,
        )
    }

    #[cfg(feature = "layout-shoal")]
    pub(super) fn transition_surface_clip(
        &mut self,
        bounds: Rect,
        meter: &OperationWorkMeter,
    ) -> Result<usize> {
        meter.charge_emit_work(1)?;
        self.surface_clips
            .try_reserve(1)
            .map_err(|_| crate::state::containment::allocation_failed())?;
        let slot = self.surface_clips.len();
        self.surface_clips.push(Some(SceneSurfaceClip {
            bounds: scene_box(bounds),
            radius: 0.0,
        }));
        Ok(slot)
    }

    pub(super) fn marker(
        &mut self,
        neo: bool,
        spec: Option<CanonicalMarkerSpec>,
        ink: Color,
        outline: Option<Color>,
        width: f64,
    ) -> SceneMarkerRef {
        let key = MarkerKey {
            neo,
            color: ink.channels(),
            casing: outline.map(Color::channels),
        };
        let index = *self.marker_slots.entry(key).or_insert_with(|| {
            let marker = if let Some(spec) = spec {
                let mut compact = spec.compact(solid_color(ink));
                let casing_width = width + 2.0;
                if let Some(outline) = outline.filter(|_| spec.casing(casing_width).is_some()) {
                    let casing_width = casing_width
                        * compact
                            .view_box
                            .map_or(1.0, |bounds| bounds.width / compact.width);
                    let setback = (casing_width
                        - compact.paint.stroke.map_or(0.0, |stroke| stroke.width))
                        / 2.0;
                    let body = setback_commands(compact.commands, setback);
                    let foreground = Some((compact.commands.to_vec(), compact.paint));
                    compact.paint = ScenePaint {
                        fill: None,
                        stroke: Some(SceneStroke {
                            line_cap: SceneLineCap::Round,
                            line_join: SceneLineJoin::Round,
                            ..SceneStroke::new(solid_color(outline), casing_width)
                        }),
                    };
                    compact.overflow_visible = Some(true);
                    Marker {
                        spec: compact,
                        body,
                        foreground,
                    }
                } else {
                    Marker {
                        spec: compact,
                        body: Vec::new(),
                        foreground: None,
                    }
                }
            } else {
                let (mut spec, body) = super::style::compact_classic_barb(neo, solid_color(ink));
                if let Some(outline) = outline {
                    let casing = setback_commands(&body, 1.0);
                    let foreground = Some((body, spec.paint));
                    spec.paint = ScenePaint {
                        fill: None,
                        stroke: Some(SceneStroke {
                            line_join: SceneLineJoin::Round,
                            ..SceneStroke::new(solid_color(outline), 2.0)
                        }),
                    };
                    spec.overflow_visible = Some(true);
                    Marker {
                        spec,
                        body: casing,
                        foreground,
                    }
                } else {
                    Marker {
                        spec,
                        body,
                        foreground: None,
                    }
                }
            };
            let index = self.markers.len();
            self.markers.push(marker);
            index
        });
        SceneMarkerRef(index)
    }
}

fn setback_commands(commands: &[ScenePathCommand], setback: f64) -> Vec<ScenePathCommand> {
    commands
        .iter()
        .copied()
        .map(|command| match command {
            ScenePathCommand::MoveTo([x, y]) => ScenePathCommand::MoveTo([x - setback, y]),
            ScenePathCommand::LineTo([x, y]) => ScenePathCommand::LineTo([x - setback, y]),
            _ => command,
        })
        .collect()
}

impl Item {
    fn borrowed<'a>(&'a self, families: &'a [SceneFontFamily<'a>]) -> SceneItem<'a> {
        match self {
            Self::Rect(rect) => SceneItem::Rect(*rect),
            Self::Circle(circle) => SceneItem::Circle(*circle),
            Self::Path(item) => {
                let path = ScenePath {
                    commands: &item.commands,
                    paint: item.paint,
                    start_marker: None,
                    end_marker: item.marker,
                };
                if let Some((frame, cutouts, separate_markers)) = &item.window {
                    SceneItem::WindowedPath {
                        path,
                        window: SceneClipWindow {
                            frame: *frame,
                            cutouts,
                            circle_cutouts: &[],
                            separate_markers: *separate_markers,
                        },
                    }
                } else {
                    SceneItem::Path(path)
                }
            }
            Self::Text(text) => SceneItem::Text(SceneText {
                text: &text.text,
                position: text.position,
                dy: 0.0,
                anchor: text.anchor,
                baseline: SceneTextBaseline::Alphabetic,
                style: SceneTextStyle {
                    families,
                    size: text.size,
                    weight: text.weight,
                    style: text.style,
                    fill: text.fill,
                },
                reserved_bounds: None,
            }),
        }
    }
}

fn state_interaction(ctx: &StateRenderCtx<'_>, id: &str) -> Option<Interaction> {
    use merman_render_core::svg_security::{
        MermaidNavigationSecurity, normalize_mermaid_tooltip_attribute,
    };
    let links = ctx.links.get(id)?;
    let link = match links {
        StateSvgLinks::One(link) => link,
        StateSvgLinks::Many(links) => links.last()?,
    };
    let href = merman_render_core::svg_security::resolve_mermaid_navigation_href(
        &link.url,
        MermaidNavigationSecurity::from_security_level_loose(ctx.security_level_loose),
    )
    .map(|href| href.as_str().to_owned());
    let tooltip = (!link.tooltip.is_empty()).then(|| {
        if ctx.security_level_loose {
            link.tooltip.clone()
        } else {
            normalize_mermaid_tooltip_attribute(&link.tooltip).to_owned()
        }
    });
    Some(Interaction {
        owner: id.to_owned(),
        href,
        target: ctx.security_level_loose.then_some("_blank"),
        tooltip,
    })
}

pub(super) fn scene_box(rect: Rect) -> SceneBox {
    SceneBox {
        x: rect.x0,
        y: rect.y0,
        width: rect.width(),
        height: rect.height(),
    }
}

pub(super) fn solid_color(color: Color) -> SceneColor {
    let [red, green, blue, alpha] = color.channels().map(f64::from);
    SceneColor {
        red,
        green,
        blue,
        alpha: alpha / 255.0,
    }
}

pub(super) fn color(value: &str) -> Result<Option<SceneColor>> {
    if value.is_empty() || value.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    Ok(Some(
        merman_model::css_color::parse(value.trim())
            .ok_or_else(|| unsupported("state-paint"))?
            .rgba,
    ))
}

pub(super) fn paint(
    fill: &str,
    stroke: &str,
    width: f64,
    style: Option<&StateNodeStylePlan>,
) -> Result<ScenePaint> {
    let fill = color(
        style
            .and_then(StateNodeStylePlan::fill_override)
            .unwrap_or(fill),
    )?;
    let stroke = color(
        style
            .and_then(StateNodeStylePlan::stroke_override)
            .unwrap_or(stroke),
    )?;
    let width = style
        .and_then(StateNodeStylePlan::stroke_width_override)
        .unwrap_or(width);
    let opacity = style
        .and_then(StateNodeStylePlan::fill_opacity)
        .unwrap_or(1.0);
    Ok(ScenePaint {
        fill: fill.map(|mut color| {
            color.alpha *= opacity;
            color
        }),
        stroke: stroke
            .filter(|_| width > 0.0)
            .map(|color| SceneStroke::new(color, width)),
    })
}

pub(super) fn surface_paint(
    ctx: &StateRenderCtx<'_>,
    surface: crate::state::StateTerminalSurface,
    style: Option<&StateNodeStylePlan>,
) -> Result<ScenePaint> {
    use crate::state::StateTerminalPaintProperty::{Fill, Stroke};
    let compatibility = ctx.style_plan.compatibility();
    paint(
        &compatibility.terminal_paint_css(surface, Fill, ctx.diagram_id),
        &compatibility.terminal_paint_css(surface, Stroke, ctx.diagram_id),
        compatibility.terminal_stroke_width_value(surface),
        style,
    )
}

pub(super) fn rect(bounds: Rect, radius: f64, paint: ScenePaint) -> Item {
    Item::Rect(SceneRect {
        bounds: scene_box(bounds),
        radius: radius.max(0.0),
        paint,
    })
}

pub(super) fn circle(radius: f64, paint: ScenePaint) -> Item {
    Item::Circle(SceneCircle {
        center: [0.0, 0.0],
        radius,
        paint,
    })
}

pub(super) fn backplate(
    plate: merman_render_core::theme_svg::edge_label_background::EdgeLabelBackplate,
) -> Item {
    let mut fill = solid_color(plate.fill);
    fill.alpha *= plate.fill_opacity;
    rect(
        plate.bounds,
        plate.radius,
        ScenePaint {
            fill: Some(fill),
            stroke: plate
                .stroke
                .map(|(color, width)| SceneStroke::new(solid_color(color), width)),
        },
    )
}

pub(super) fn path(
    commands: Vec<ScenePathCommand>,
    paint: ScenePaint,
    marker: Option<SceneMarkerRef>,
    window: Option<TransitionWindow>,
) -> Item {
    Item::Path(PathPaint {
        commands,
        paint,
        marker,
        window,
        contrast_pass: None,
    })
}

pub(super) fn contrast_path(
    clip: Option<usize>,
    commands: Vec<ScenePathCommand>,
    mut stroke: SceneStroke,
    marker: Option<SceneMarkerRef>,
    window: Option<TransitionWindow>,
) -> Item {
    let contrast_pass = clip.map(|clip| {
        let color = stroke.color;
        stroke.color.alpha = 0.0;
        SceneEdgeLayer {
            clip,
            color,
            start_marker: None,
            end_marker: marker,
        }
    });
    Item::Path(PathPaint {
        commands,
        paint: ScenePaint {
            fill: None,
            stroke: Some(stroke),
        },
        marker: if contrast_pass.is_some() {
            None
        } else {
            marker
        },
        window,
        contrast_pass,
    })
}

pub(super) fn path_commands(d: &str, meter: &OperationWorkMeter) -> Result<Vec<ScenePathCommand>> {
    meter.charge_emit_work(d.len().div_ceil(16))?;
    let path = BezPath::from_svg(d).map_err(|_| Error::InvalidModel {
        message: "invalid prepared State path".to_owned(),
    })?;
    Ok(path
        .elements()
        .iter()
        .map(|element| {
            let point = |point: Point| [point.x, point.y];
            match *element {
                PathEl::MoveTo(end) => ScenePathCommand::MoveTo(point(end)),
                PathEl::LineTo(end) => ScenePathCommand::LineTo(point(end)),
                PathEl::QuadTo(control, end) => ScenePathCommand::QuadTo {
                    control: point(control),
                    end: point(end),
                },
                PathEl::CurveTo(control1, control2, end) => ScenePathCommand::CubicTo {
                    control1: point(control1),
                    control2: point(control2),
                    end: point(end),
                },
                PathEl::ClosePath => ScenePathCommand::Close,
            }
        })
        .collect())
}

pub(super) fn append_text(
    items: &mut Vec<Item>,
    text: String,
    position: [f64; 2],
    anchor: SceneTextAnchor,
    style: &TextStyle,
    ink: &str,
) -> Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    let Some(fill) = color(ink)? else {
        return Ok(());
    };
    let font = style
        .font_family
        .as_deref()
        .map(|stack| parse_css_font_stack(stack).ok_or_else(|| unsupported("state-font-family")))
        .transpose()?
        .map_or_else(Vec::new, |stack| {
            stack
                .resolved_families()
                .map(|(name, generic)| (name.to_owned(), generic))
                .collect()
        });
    items.push(Item::Text(TextPaint {
        text,
        position,
        anchor,
        font,
        size: style.font_size,
        weight: style
            .font_weight
            .as_deref()
            .and_then(|weight| match weight {
                "normal" => Some(400),
                "bold" => Some(700),
                _ => weight.parse().ok(),
            }),
        style: match style.font_style.as_deref() {
            Some("italic") => FontStyle::Italic,
            Some("oblique") => FontStyle::Oblique,
            _ => FontStyle::Normal,
        },
        fill,
    }));
    Ok(())
}

pub(super) struct Label<'a> {
    pub text: &'a str,
    pub measured: Option<&'a StateNativeLabelGeometry>,
    pub position: [f64; 2],
    pub centered: bool,
    pub style: &'a TextStyle,
    pub ink: &'a str,
}

impl Label<'_> {
    pub(super) fn append(self, items: &mut Vec<Item>, ctx: &StateRenderCtx<'_>) -> Result<()> {
        ctx.work_meter.charge_emit_work(self.text.len().max(1))?;
        admit_text(self.text)?;
        let [x, y] = self.position;
        let anchor = if self.centered {
            SceneTextAnchor::Middle
        } else {
            SceneTextAnchor::Start
        };
        if let Some(geometry) = self.measured {
            let row_x = x + if self.centered {
                0.0
            } else {
                geometry.baseline_x_px()
            };
            for row in 0..geometry.line_count() {
                let row_y = y + geometry.baseline_y_px(row).unwrap_or_default();
                let Some(text) = geometry.measured_line(row) else {
                    return Err(unsupported("state-styled-markdown"));
                };
                append_text(
                    items,
                    text.to_owned(),
                    [row_x, row_y],
                    anchor,
                    self.style,
                    self.ink,
                )?;
            }
            return Ok(());
        }
        let lines = crate::state::label::state_svg_plain_lines(self.text);
        for (index, text) in lines.into_iter().enumerate() {
            let dy = (1.1 + index as f64 * 1.1) * self.style.font_size;
            append_text(items, text, [x, y + dy], anchor, self.style, self.ink)?;
        }
        Ok(())
    }
}

pub(super) fn admit_text(text: &str) -> Result<()> {
    let text = merman_render_core::text::line_break::mermaid_html_breaks_to_newlines(text);
    if text.contains(['<', '>']) || text.contains("$$") {
        return Err(unsupported("state-label-markup-or-math"));
    }
    Ok(())
}

pub(super) fn label_ink<'a>(style: Option<&'a StateNodeStylePlan>, default: &'a str) -> &'a str {
    style
        .and_then(|style| {
            style
                .label_style_attr()
                .split(';')
                .filter_map(|declaration| {
                    let (key, value) = declaration.split_once(':')?;
                    matches!(key.trim(), "color" | "fill")
                        .then(|| value.trim_end_matches("!important").trim())
                })
                .next_back()
        })
        .unwrap_or(default)
}
