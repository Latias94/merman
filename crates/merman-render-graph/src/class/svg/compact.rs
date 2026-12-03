use std::{cell::RefCell, fmt, ops::Range};

use kurbo::{BezPath, PathEl, Point, Rect, Vec2};
use merman_model::{OperationPhase, presentation::PresentationConfig};
#[cfg(feature = "layout-shoal")]
use merman_render_core::theme_svg::edge_label_background::EdgeLabelBackplate;
use merman_render_core::{
    Error, Result,
    paint_scene::*,
    resources::OperationWorkMeter,
    svg_output::{SvgOutput, SvgOutputProfile, timing::RenderTimings},
    text::{
        FontStyle, ParsedCssFontStack, TextMeasurer, TextStyle,
        inline_html::MermaidMarkdownWordType, parse_css_font_stack, resolve_css_font_weight,
    },
};
use merman_theme_contract::v2::{Canvas, Color, Elevation, FamilyTheme, Paint, Texture};
use rustc_hash::FxHashMap;

use super::{
    Bounds, ClassDiagramLayout, ClassRenderDetails, ClassSvgContext, ClassSvgModel, SvgDiagramId,
    bounds::include_xywh,
    context::ClassEmitCheckpoint,
    render::{class_root_spec, paint_class},
};
use crate::class::ClassRenderPlan;

pub struct ClassCompactOptions<'a> {
    pub native: Option<&'a FamilyTheme>,
    pub native_canvas: Option<&'a Canvas>,
    pub canvas_background: Option<Color>,
    pub standard_debug: bool,
    pub trusted_theme_css: bool,
    pub include_interactions: bool,
}

#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub fn with_native_compact_scene<T>(
    layout: &ClassDiagramLayout,
    model: &ClassSvgModel,
    plan: &ClassRenderPlan,
    config: &PresentationConfig,
    title: Option<&str>,
    measurer: &dyn TextMeasurer,
    context: &ClassSvgContext<'_>,
    options: ClassCompactOptions<'_>,
    #[cfg(feature = "layout-shoal")] title_cutouts: &[Rect],
    visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgDiagramId<'_>) -> Result<T>,
) -> Result<T> {
    let meter = context.work_meter;
    meter.checkpoint(OperationPhase::Emit)?;
    if !options.standard_debug {
        return Err(unsupported("class-diagnostics"));
    }
    if plan.render_config.look == "handDrawn" || plan.relation_theme.sketch_edges {
        return Err(unsupported("class-hand-drawn"));
    }
    if plan.render_config.look != "classic"
        || plan
            .typography_theme
            .css_binding()
            .look_defs
            .uses_gradient()
    {
        return Err(unsupported("class-look"));
    }
    if let Some(css) = config.get_str("themeCSS") {
        meter.charge_emit_work(css.len())?;
        if !matches!(css.trim(), "" | "{ /* ERROR: Unbalanced CSS */ }") {
            return Err(if options.trusted_theme_css {
                unsupported("class-authored-css")
            } else {
                Error::UntrustedThemeCss
            });
        }
    }
    let override_paint = options.canvas_background.map(Paint::Solid);
    let paint = override_paint
        .as_ref()
        .or_else(|| options.native.map(|theme| &theme.roles.canvas));
    let canvas = match paint {
        Some(Paint::Solid(color)) => (color.channels()[3] != 0).then(|| solid(*color)),
        None => None,
        Some(_) => return Err(unsupported("class-canvas-paint")),
    };
    if canvas.is_some()
        && options.native_canvas.is_some_and(|canvas| {
            canvas
                .textures
                .iter()
                .any(|texture| !matches!(texture, Texture::None))
        })
    {
        return Err(unsupported("class-canvas-texture"));
    }
    let elevation = options
        .native
        .map_or(&Elevation::Flat, |theme| &theme.elevation);
    let shadows = hard_shadows(elevation)?;
    let scene = RefCell::new(ClassScene::new(
        shadows,
        options.include_interactions,
        plan,
    )?);
    let emit = ClassEmitCheckpoint {
        work_meter: meter,
        scene: Some(&scene),
    };
    let view = paint_class(
        &mut NoClassXml(meter),
        layout,
        model,
        plan,
        config,
        title,
        measurer,
        context,
        emit,
        [None; 2],
        &mut RenderTimings::default(),
        &mut ClassRenderDetails::default(),
        #[cfg(feature = "layout-shoal")]
        title_cutouts,
    )?;
    let mut scene = scene.into_inner();
    if let Some(title) = &view.title {
        scene.begin(SceneRole::Annotation, None);
        let style = plan.render_config.native_style.as_ref().map_or_else(
            || plan.render_config.text_style(),
            |native| &native.title_style,
        );
        scene.text(
            title.text,
            [title.x, title.y],
            SceneTextAnchor::Middle,
            style,
            color(plan.relation_theme.diagram_title_css_default())?,
        )?;
    }
    let view_box = context
        .viewport
        .plan(class_root_spec(&view, plan))?
        .view_box()
        .ok_or_else(|| invalid("Class viewport requires a viewBox"))?;
    let viewport = SceneViewport {
        view_box: SceneBox {
            x: view_box.min_x,
            y: view_box.min_y,
            width: view_box.width,
            height: view_box.height,
        },
        width: view_box.width,
        height: view_box.height,
        canvas,
    };
    scene.visit(
        viewport,
        SceneMetadata {
            title: model.model().acc_title.as_deref().or(title),
            description: model.model().acc_descr.as_deref(),
        },
        meter,
        |scene| visit(scene, SceneEdgeLayers::default(), context.diagram_id),
    )
}

struct NoClassXml<'a>(&'a OperationWorkMeter);

impl fmt::Write for NoClassXml<'_> {
    fn write_str(&mut self, _: &str) -> fmt::Result {
        unreachable!("Class scene cannot write XML")
    }
}

impl SvgOutput for NoClassXml<'_> {
    fn push_str(&mut self, _: &str) {
        unreachable!("Class scene cannot write XML")
    }
    fn push(&mut self, _: char) {
        unreachable!("Class scene cannot write XML")
    }
    fn len(&self) -> usize {
        0
    }
    fn as_str(&self) -> &str {
        ""
    }
    fn replace_range(&mut self, _: Range<usize>, _: &str) -> Result<()> {
        Err(invalid("Class scene cannot write XML"))
    }
    fn checkpoint(&mut self) -> Result<()> {
        self.0.checkpoint(OperationPhase::Emit).map_err(Into::into)
    }
}

fn hard_shadows(elevation: &Elevation) -> Result<Vec<(Vec2, ScenePaint)>> {
    match elevation {
        Elevation::Flat => Ok(Vec::new()),
        Elevation::Shadows { layers } if layers.iter().all(|layer| layer.blur == 0.0) => Ok(layers
            .iter()
            .filter(|layer| layer.opacity > 0.0 && layer.color.channels()[3] != 0)
            .map(|layer| {
                let mut fill = solid(layer.color);
                fill.alpha *= layer.opacity;
                (
                    Vec2::new(layer.dx, layer.dy),
                    ScenePaint {
                        fill: Some(fill),
                        stroke: None,
                    },
                )
            })
            .collect()),
        _ => Err(unsupported("class-elevation")),
    }
}

pub(super) fn unsupported(reason: &'static str) -> Error {
    Error::UnsupportedSvgOutputProfile {
        profile: SvgOutputProfile::NativeCompact,
        reason,
    }
}

fn invalid(message: &'static str) -> Error {
    Error::InvalidModel {
        message: message.to_owned(),
    }
}

pub(super) fn color(token: &str) -> Result<SceneColor> {
    merman_model::css_color::parse(token.trim())
        .map(|color| color.rgba)
        .ok_or_else(|| unsupported("class-paint"))
}

pub(super) fn solid(color: Color) -> SceneColor {
    let [red, green, blue, alpha] = color.channels().map(f64::from);
    SceneColor {
        red,
        green,
        blue,
        alpha: alpha / 255.0,
    }
}

pub(super) fn width(token: &str) -> Result<f64> {
    merman_render_core::mermaid_style::parse_css_absolute_length_px(token)
        .filter(|width| width.is_finite() && *width >= 0.0)
        .ok_or_else(|| unsupported("class-stroke-width"))
}

pub(super) fn stroke(token: &str, width: f64) -> Result<Option<SceneStroke>> {
    if token != "none" && width > 0.0 {
        Ok(Some(SceneStroke::new(color(token)?, width)))
    } else {
        Ok(None)
    }
}

pub(super) fn fill(token: &str) -> Result<Option<SceneColor>> {
    if token == "none" {
        Ok(None)
    } else {
        Ok(Some(color(token)?))
    }
}

pub(super) fn scene_box(bounds: Rect) -> SceneBox {
    SceneBox {
        x: bounds.x0,
        y: bounds.y0,
        width: bounds.width(),
        height: bounds.height(),
    }
}

pub(super) fn commands(
    data: &str,
    offset: Vec2,
    meter: &OperationWorkMeter,
) -> Result<Vec<ScenePathCommand>> {
    meter.charge_emit_work(data.len())?;
    let path = BezPath::from_svg(data).map_err(|_| invalid("invalid generated Class path"))?;
    let at = |point: Point| [point.x + offset.x, point.y + offset.y];
    Ok(path
        .elements()
        .iter()
        .copied()
        .map(|event| match event {
            PathEl::MoveTo(point) => ScenePathCommand::MoveTo(at(point)),
            PathEl::LineTo(point) => ScenePathCommand::LineTo(at(point)),
            PathEl::QuadTo(control, end) => ScenePathCommand::QuadTo {
                control: at(control),
                end: at(end),
            },
            PathEl::CurveTo(first, second, end) => ScenePathCommand::CubicTo {
                control1: at(first),
                control2: at(second),
                end: at(end),
            },
            PathEl::ClosePath => ScenePathCommand::Close,
        })
        .collect())
}

pub(super) fn plain(text: &str) -> Result<String> {
    let normalized = merman_render_core::text::line_break::mermaid_html_breaks_to_newlines(text);
    let decoded = merman_render_core::entities::decode_entities_minimal_cow(&normalized);
    let trimmed = decoded.trim();
    let annotation = trimmed
        .strip_prefix("<<")
        .and_then(|text| text.strip_suffix(">>"))
        .is_some_and(|text| !text.contains(['<', '>']));
    let has_markup = trimmed.as_bytes().windows(2).any(|pair| {
        pair[0] == b'<' && (pair[1].is_ascii_alphabetic() || matches!(pair[1], b'/' | b'!' | b'?'))
    });
    if merman_render_core::math::contains_delimited_math(trimmed) {
        return Err(unsupported("class-math-label"));
    }
    if has_markup && !annotation {
        return Err(unsupported("class-html-label"));
    }
    Ok(decoded.into_owned())
}

pub(super) fn member_style(base: &TextStyle, style: &str) -> Result<TextStyle> {
    let mut text_style = base.clone();
    for declaration in style
        .split(';')
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let Some((property, value)) = declaration.split_once(':') else {
            return Err(unsupported("class-member-style"));
        };
        match (property.trim(), value.trim()) {
            ("font-style", "italic" | "normal" | "oblique") => {
                text_style.font_style = Some(value.trim().to_owned());
            }
            _ => return Err(unsupported("class-member-style")),
        }
    }
    Ok(text_style)
}

pub(super) struct OwnedPath {
    pub commands: Vec<ScenePathCommand>,
    pub paint: ScenePaint,
    pub markers: [Option<SceneMarkerRef>; 2],
    pub window: Option<(Rect, Vec<Rect>, bool)>,
}

pub(super) struct OwnedMarker {
    pub view_box: Option<SceneBox>,
    pub reference: [f64; 2],
    pub size: [f64; 2],
    pub commands: Vec<ScenePathCommand>,
    pub paint: ScenePaint,
    pub ink_over_casing: Option<ScenePaint>,
}

struct OwnedText {
    text: String,
    position: [f64; 2],
    anchor: SceneTextAnchor,
    font: usize,
    size: f64,
    weight: Option<u16>,
    style: FontStyle,
    fill: SceneColor,
}

enum Item {
    Rect(SceneRect),
    Path(OwnedPath),
    Text(OwnedText),
}

struct OwnedGroup {
    id: Option<String>,
    role: SceneRole,
    items: Vec<Item>,
    interaction: Option<Interaction>,
}

pub(super) struct Interaction {
    pub owner: String,
    pub href: Option<String>,
    pub target: Option<String>,
    pub tooltip: Option<String>,
}

type MarkerKey = (u32, String, Option<[u8; 4]>);

pub(super) struct ClassScene {
    groups: Vec<OwnedGroup>,
    depth: Vec<SceneRect>,
    shadows: Vec<(Vec2, ScenePaint)>,
    marker_indices: FxHashMap<MarkerKey, SceneMarkerRef>,
    markers: Vec<OwnedMarker>,
    fonts: Vec<ParsedCssFontStack>,
    font_indices: FxHashMap<String, usize>,
    pub include_interactions: bool,
    pub class_text: SceneColor,
    pub main_background: String,
    pub edge_background: Option<SceneColor>,
    pub text_style: TextStyle,
}

impl ClassScene {
    fn new(
        shadows: Vec<(Vec2, ScenePaint)>,
        include_interactions: bool,
        plan: &ClassRenderPlan,
    ) -> Result<Self> {
        let css = plan.typography_theme.css_binding();
        Ok(Self {
            groups: Vec::new(),
            depth: Vec::new(),
            shadows,
            marker_indices: FxHashMap::default(),
            markers: Vec::new(),
            fonts: Vec::new(),
            font_indices: FxHashMap::default(),
            include_interactions,
            class_text: color(&css.class_text)?,
            main_background: css.main_bkg.clone(),
            edge_background: fill(
                plan.relation_theme
                    .native_edge_label_background()
                    .unwrap_or(&css.main_bkg),
            )?,
            text_style: plan.render_config.text_style().clone(),
        })
    }

    pub(super) fn begin(&mut self, role: SceneRole, id: Option<&str>) {
        self.groups.push(OwnedGroup {
            role,
            id: id.map(str::to_owned),
            items: Vec::new(),
            interaction: None,
        });
    }

    pub(super) fn interaction(&mut self, interaction: Interaction) {
        if let Some(group) = self.groups.last_mut() {
            group.interaction = Some(interaction);
        }
    }

    fn push(&mut self, item: Item) {
        self.groups
            .last_mut()
            .expect("Class paint group")
            .items
            .push(item);
    }

    pub(super) fn rect(&mut self, rect: Rect, radius: f64, paint: ScenePaint) {
        self.push(Item::Rect(SceneRect {
            bounds: scene_box(rect),
            radius,
            paint,
        }));
    }

    pub(super) fn depth(&mut self, bounds: Rect, radius: f64) {
        self.depth
            .extend(self.shadows.iter().map(|&(offset, paint)| SceneRect {
                bounds: scene_box(bounds + offset),
                radius,
                paint,
            }));
    }

    pub(super) fn include_depth_bounds(&self, bounds: &mut Option<Bounds>) {
        for rect in &self.depth {
            let SceneBox {
                x,
                y,
                width,
                height,
            } = rect.bounds;
            include_xywh(bounds, x, y, width, height);
        }
    }

    pub(super) fn path(&mut self, path: OwnedPath) {
        self.push(Item::Path(path));
    }

    pub(super) fn marker(
        &mut self,
        key: MarkerKey,
        prepare: impl FnOnce() -> Result<OwnedMarker>,
    ) -> Result<SceneMarkerRef> {
        if let Some(&index) = self.marker_indices.get(&key) {
            return Ok(index);
        }
        let index = SceneMarkerRef(self.markers.len());
        self.markers.push(prepare()?);
        self.marker_indices.insert(key, index);
        Ok(index)
    }

    #[cfg(feature = "layout-shoal")]
    pub(super) fn backplate(&mut self, plate: EdgeLabelBackplate) {
        let mut fill = solid(plate.fill);
        fill.alpha *= plate.fill_opacity;
        self.rect(
            plate.bounds,
            plate.radius,
            ScenePaint {
                fill: Some(fill),
                stroke: plate
                    .stroke
                    .map(|(border, width)| SceneStroke::new(solid(border), width)),
            },
        );
    }

    pub(super) fn text(
        &mut self,
        text: &str,
        position: [f64; 2],
        anchor: SceneTextAnchor,
        style: &TextStyle,
        fill: SceneColor,
    ) -> Result<()> {
        if text.trim().is_empty() {
            return Ok(());
        }
        let stack = style.font_family.as_deref().unwrap_or("sans-serif");
        let font = if let Some(&index) = self.font_indices.get(stack) {
            index
        } else {
            let index = self.fonts.len();
            self.fonts
                .push(parse_css_font_stack(stack).ok_or_else(|| unsupported("class-font-family"))?);
            self.font_indices.insert(stack.to_owned(), index);
            index
        };
        let weight = style
            .font_weight
            .as_deref()
            .map(|weight| {
                resolve_css_font_weight(weight, 400).ok_or_else(|| unsupported("class-font-weight"))
            })
            .transpose()?;
        let style_value = match style.font_style.as_deref() {
            None | Some("normal") => FontStyle::Normal,
            Some("italic") => FontStyle::Italic,
            Some("oblique") => FontStyle::Oblique,
            Some(_) => return Err(unsupported("class-font-style")),
        };
        self.push(Item::Text(OwnedText {
            text: text.to_owned(),
            position,
            anchor,
            font,
            size: style.font_size,
            weight,
            style: style_value,
            fill,
        }));
        Ok(())
    }

    pub(super) fn html_text(
        &mut self,
        text: &str,
        bounds: Rect,
        anchor: SceneTextAnchor,
        style: &TextStyle,
        fill: SceneColor,
    ) -> Result<()> {
        let text = plain(text)?;
        self.plain_html_text(&text, bounds, anchor, style, fill)
    }

    pub(super) fn html_member_text(
        &mut self,
        text: &str,
        bounds: Rect,
        anchor: SceneTextAnchor,
        style: &TextStyle,
        fill: SceneColor,
    ) -> Result<()> {
        let text = merman_render_core::entities::decode_entities_minimal_cow(text);
        self.plain_html_text(&text, bounds, anchor, style, fill)
    }

    fn plain_html_text(
        &mut self,
        text: &str,
        bounds: Rect,
        anchor: SceneTextAnchor,
        style: &TextStyle,
        fill: SceneColor,
    ) -> Result<()> {
        let x = if matches!(anchor, SceneTextAnchor::Middle) {
            bounds.center().x
        } else {
            bounds.x0
        };
        let line_count = text.lines().count().max(1) as f64;
        let line_height = (bounds.height() / line_count).max(style.font_size);
        for (index, line) in text.lines().enumerate() {
            let baseline = bounds.y0 + (index as f64 + 0.5) * line_height + style.font_size * 0.34;
            self.text(line, [x, baseline], anchor, style, fill)?;
        }
        Ok(())
    }

    pub(super) fn svg_words(
        &mut self,
        lines: &[Vec<String>],
        origin: Point,
        anchor: SceneTextAnchor,
        style: &TextStyle,
        fill: SceneColor,
    ) -> Result<()> {
        for (index, row) in lines.iter().enumerate() {
            self.text(
                &row.join(" "),
                [
                    origin.x,
                    origin.y + svg_row_baseline(index, style.font_size),
                ],
                anchor,
                style,
                fill,
            )?;
        }
        Ok(())
    }

    pub(super) fn markdown(
        &mut self,
        lines: &[Vec<(String, MermaidMarkdownWordType)>],
        origin: Point,
        anchor: SceneTextAnchor,
        style: &TextStyle,
        fill: SceneColor,
        measurer: &dyn TextMeasurer,
    ) -> Result<()> {
        use merman_render_core::text::inline_html::svg_markdown_word_style;
        for (index, row) in lines.iter().enumerate() {
            let baseline = origin.y + svg_row_baseline(index, style.font_size);
            if let Some((_, kind)) = row.first()
                && row.iter().all(|(_, next)| next == kind)
            {
                let style = markdown_style(style, *kind);
                let words = row
                    .iter()
                    .map(|(word, _)| word.as_str())
                    .collect::<Vec<_>>();
                self.text(&words.join(" "), [origin.x, baseline], anchor, &style, fill)?;
                continue;
            }
            let spans = row
                .iter()
                .enumerate()
                .map(|(index, (word, kind))| {
                    let text = if index == 0 {
                        word.clone()
                    } else {
                        format!(" {word}")
                    };
                    let measured = svg_markdown_word_style(style, *kind);
                    let advance = measurer.measure_svg_text_computed_length_px(&text, &measured);
                    (text, markdown_style(style, *kind), advance)
                })
                .collect::<Vec<_>>();
            let mut x = origin.x;
            if matches!(anchor, SceneTextAnchor::Middle) {
                x -= spans.iter().map(|(_, _, advance)| advance).sum::<f64>() / 2.0;
            }
            for (word, style, advance) in spans {
                self.text(&word, [x, baseline], SceneTextAnchor::Start, &style, fill)?;
                x += advance;
            }
        }
        Ok(())
    }

    fn visit<T>(
        &self,
        viewport: SceneViewport,
        metadata: SceneMetadata<'_>,
        meter: &OperationWorkMeter,
        visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
    ) -> Result<T> {
        let fonts: Vec<Vec<_>> = self
            .fonts
            .iter()
            .map(|font| {
                font.resolved_families()
                    .map(|(name, generic)| {
                        generic.map_or(SceneFontFamily::Named(name), SceneFontFamily::Generic)
                    })
                    .collect()
            })
            .collect();
        let marker_parts = self
            .markers
            .iter()
            .map(|marker| {
                marker.ink_over_casing.map(|paint| SceneMarkerPart {
                    commands: &marker.commands,
                    paint,
                })
            })
            .collect::<Vec<_>>();
        let markers = self
            .markers
            .iter()
            .zip(&marker_parts)
            .map(|(marker, part)| SceneMarker {
                view_box: marker.view_box,
                reference: marker.reference,
                width: marker.size[0],
                height: marker.size[1],
                units: SceneMarkerUnits::UserSpaceOnUse,
                orient: SceneMarkerOrient::Auto,
                round_stroke: false,
                commands: &marker.commands,
                paint: marker.paint,
                extra_parts: part.as_slice(),
                overflow_visible: Some(part.is_some()),
            })
            .collect::<Vec<_>>();
        let depth = self
            .depth
            .iter()
            .map(|rect| SceneItem::Rect(*rect))
            .collect::<Vec<_>>();
        let mut groups = Vec::new();
        if !depth.is_empty() {
            groups.push(SceneGroup {
                id: None,
                role: SceneRole::Depth,
                effects: None,
                interaction: None,
                items: &depth,
            });
        }
        let items = self
            .groups
            .iter()
            .map(|group| {
                group
                    .items
                    .iter()
                    .map(|item| item.as_scene(&fonts))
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
                        target: interaction.target.as_deref(),
                        tooltip: interaction.tooltip.as_deref(),
                    })
            })
            .collect::<Vec<_>>();
        for ((group, items), interaction) in self.groups.iter().zip(&items).zip(&interactions) {
            meter.charge_emit_work(items.len().saturating_add(1))?;
            if !items.is_empty() {
                groups.push(SceneGroup {
                    id: group.id.as_deref().and_then(SvgDiagramId::new),
                    role: group.role,
                    effects: None,
                    interaction: interaction.as_ref(),
                    items,
                });
            }
        }
        visit(&PaintScene {
            viewport,
            metadata,
            markers: &markers,
            groups: &groups,
        })
    }
}

fn svg_row_baseline(index: usize, size: f64) -> f64 {
    (1.0 + index as f64 * 1.1) * size
}

fn markdown_style(style: &TextStyle, kind: MermaidMarkdownWordType) -> TextStyle {
    let mut style = style.clone();
    if kind == MermaidMarkdownWordType::Em {
        style.font_style = Some("italic".to_owned());
    }
    if kind == MermaidMarkdownWordType::Strong {
        style.font_weight = Some("bold".to_owned());
    }
    style
}

impl Item {
    fn as_scene<'a>(&'a self, fonts: &'a [Vec<SceneFontFamily<'a>>]) -> SceneItem<'a> {
        match self {
            Self::Rect(rect) => SceneItem::Rect(*rect),
            Self::Path(path) => {
                let [start_marker, end_marker] = path.markers;
                let item = ScenePath {
                    commands: &path.commands,
                    paint: path.paint,
                    start_marker,
                    end_marker,
                };
                if let Some((frame, cutouts, separate_markers)) = &path.window {
                    SceneItem::WindowedPath {
                        path: item,
                        window: SceneClipWindow {
                            frame: *frame,
                            cutouts,
                            circle_cutouts: &[],
                            separate_markers: *separate_markers,
                        },
                    }
                } else {
                    SceneItem::Path(item)
                }
            }
            Self::Text(text) => SceneItem::Text(SceneText {
                text: &text.text,
                position: text.position,
                dy: 0.0,
                anchor: text.anchor,
                baseline: SceneTextBaseline::Alphabetic,
                reserved_bounds: None,
                style: SceneTextStyle {
                    families: &fonts[text.font],
                    size: text.size,
                    weight: text.weight,
                    style: text.style,
                    fill: text.fill,
                },
            }),
        }
    }
}
