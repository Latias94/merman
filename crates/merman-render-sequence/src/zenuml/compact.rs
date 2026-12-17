//! Direct `PaintScene` builder for prepared ZenUML diagrams under `native-compact`.

#![forbid(unsafe_code)]

use std::{
    borrow::Cow,
    collections::{BTreeMap, HashSet},
};

use kurbo::{BezPath, PathEl, Vec2};
use merman_model::{
    OperationPhase,
    families::zenuml::ZenumlDiagramModel,
    text::{decode_html_entities_to_unicode, decode_mermaid_entities_to_unicode},
};
use merman_render_core::{
    Error, Result,
    number_format::canonicalize_number,
    paint_scene::{positioned::*, *},
    resources::OperationWorkMeter,
    root_svg::RootViewportContext,
    text::{
        FontStyle, ParsedCssFontStack, TextMeasurer, parse_css_font_stack, resolve_css_font_weight,
    },
    theme_svg::elevation::{self as elevation_svg, HardShadows},
    xml::is_xml_1_0_char,
};
use merman_theme_contract::v2::{Color, Elevation, MarkerStyle};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

use super::{
    ZenumlArrowStyle, ZenumlCreationLayout, ZenumlDiagramLayout, ZenumlDividerLayout,
    ZenumlFragmentLayout, ZenumlGroupLayout, ZenumlLayoutFragmentKind, ZenumlMessageLayout,
    ZenumlParticipantLayout, ZenumlReturnLayout, ZenumlSelfCallLayout, ZenumlSourceStyle,
    finite_layout_geometry,
    native_theme::ZenumlNativeStyle,
    resolve_zenuml_emojis_in_text, resolve_zenuml_title,
    svg::{
        CONTENT_PADDING, FRAME_HEADER_HEIGHT, MAX_MARKDOWN_COMMENT_BYTES,
        ZENUML_DEFAULT_TITLE_FILL, comment_entity_name_len, comment_entity_terminator,
        participant_rect,
    },
    zenuml_emoji_unicode, zenuml_participant_icon_key,
};

const EMOJI_FONT_FAMILY: &str =
    "'Apple Color Emoji','Segoe UI Emoji','Noto Color Emoji','Twemoji Mozilla',sans-serif";
const OPEN_ARROW_POINTS: [[f64; 2]; 3] = [[1.0, 1.25], [6.15, 4.5], [1.0, 7.75]];
const CLASSIC_ARROW_POINTS: [[f64; 2]; 3] = [[1.0, 1.25], [6.15, 4.5], [1.0, 7.75]];
const FILLED_ARROW_POINTS: [[f64; 2]; 3] = [[0.75, 0.75], [6.25, 4.5], [0.75, 8.25]];
const STEALTH_ARROW_POINTS: [[f64; 2]; 4] = [[0.75, 0.75], [6.25, 4.5], [0.75, 8.25], [2.5, 4.5]];
const SELF_RETURN_ICON_SCALE: f64 = 0.0234375;
const SELF_RETURN_ICON_PATHS: [&str; 2] = [
    "M256 0C114.84 0 0 114.84 0 256s114.84 256 256 256 256-114.84 256-256S397.16 0 256 0Zm0 469.33c-117.63 0-213.33-95.7-213.33-213.33S138.37 42.67 256 42.67 469.33 138.37 469.33 256 373.63 469.33 256 469.33Z",
    "M288 192h-87.16l27.58-27.58a21.33 21.33 0 1 0-30.17-30.17l-64 64a21.33 21.33 0 0 0 0 30.17l64 64a21.33 21.33 0 0 0 30.17-30.17l-27.58-27.58H288a53.33 53.33 0 0 1 0 106.67h-32a21.33 21.33 0 0 0 0 42.66h32a96 96 0 0 0 0-192Z",
];
const FRAGMENT_ALT_PATHS: &[&str] = &["M12 8L20 12L12 16L4 12L12 8Z"];
const FRAGMENT_CRITICAL_PATHS: &[&str] =
    &["M12 5L19 12L12 19L5 12L12 5Z", "M12 9V13", "M12 15V15.5"];
const FRAGMENT_PAR_PATHS: &[&str] = &["M5 10H19", "M5 14H19"];
const FRAGMENT_REF_PATHS: &[&str] = &[
    "M10 6H18C19.1046 6 20 6.89543 20 8V16C20 17.1046 19.1046 18 18 18H10",
    "M10 6L6 12L10 18",
];
const FRAGMENT_SECTION_DOT_XS: [f64; 7] = [1.5, 3.5, 5.5, 7.5, 9.5, 11.5, 13.5];

/// Projects the prepared ZenUML diagram geometry and resolved style directly into a `PaintScene`.
#[allow(clippy::too_many_arguments)]
pub fn with_zenuml_compact_scene<T>(
    layout: &ZenumlDiagramLayout,
    model: &ZenumlDiagramModel,
    style: &ZenumlSourceStyle,
    diagram_title: Option<&str>,
    measurer: &dyn TextMeasurer,
    root_viewport: &RootViewportContext<'_>,
    canvas: Option<SceneColor>,
    work_meter: &OperationWorkMeter,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    work_meter.checkpoint(OperationPhase::Emit)?;
    if !finite_layout_geometry(layout) {
        return Err(unsupported("zenuml non-finite geometry"));
    }

    let vertical_scale = style.typography.vertical_scale();
    if !vertical_scale.is_finite()
        || vertical_scale <= 0.0
        || canonicalize_number(style.typography.size(12.0)) <= 0.0
        || !style.typography.size(16.0).is_finite()
    {
        return Err(unsupported("zenuml font size"));
    }

    let native = style.native.as_deref();
    let shadows = if let Some(native) = native {
        validate_native_form(native)?;
        if let Elevation::Shadows { layers } = &native.elevation {
            for layer in layers.iter() {
                work_meter.charge_emit_work(1)?;
                if !layer.dx.is_finite()
                    || !layer.dy.is_finite()
                    || !layer.blur.is_finite()
                    || !(0.0..=1.0).contains(&layer.opacity)
                {
                    return Err(unsupported("zenuml elevation"));
                }
            }
        }
        Some(
            HardShadows::resolve(&native.elevation)
                .ok_or_else(|| unsupported("zenuml elevation"))?,
        )
    } else {
        None
    };

    let content_left = 1.0 + CONTENT_PADDING + layout.frame_border_left;
    let view_width =
        layout.width + content_left + CONTENT_PADDING + layout.frame_border_right + 1.0;
    let view_height =
        layout.height + (CONTENT_PADDING * 2.0 + FRAME_HEADER_HEIGHT - 1.0) * vertical_scale;
    let header_y = (FRAME_HEADER_HEIGHT + 6.0) * vertical_scale;
    if layout.width <= 0.0
        || layout.height <= 0.0
        || !content_left.is_finite()
        || !header_y.is_finite()
        || !view_width.is_finite()
        || !view_height.is_finite()
        || view_width < 2.0
        || view_height < 2.0
    {
        return Err(unsupported("zenuml viewport"));
    }

    let mut viewport_rect = Rect::new(0.0, 0.0, view_width, view_height);
    if let Some(native) = native {
        viewport_rect = viewport_rect.inflate(
            native.form.stroke_width / 2.0,
            native.form.stroke_width / 2.0,
        );
        if !matches!(native.elevation, Elevation::Flat) {
            let offset = Vec2::new(content_left, header_y);
            for participant in layout.participants.iter().chain(
                layout
                    .creations
                    .iter()
                    .map(|creation| &creation.participant),
            ) {
                work_meter.charge_emit_work(1)?;
                if participant.width < 2.0 || participant.height < 2.0 {
                    return Err(unsupported("non-finite or negative family geometry"));
                }
                let surface = participant_rect(participant) + offset;
                viewport_rect =
                    viewport_rect.union(elevation_svg::bounds(&native.elevation, surface));
            }
        }
    }
    if !viewport_rect.is_finite()
        || canonicalize_number(viewport_rect.width()) <= 0.0
        || canonicalize_number(viewport_rect.height()) <= 0.0
    {
        return Err(unsupported("zenuml viewport"));
    }
    let scene_viewport = viewport(viewport_rect, root_viewport, canvas)?;

    let palette = ZenumlPalette::resolve(style, native)?;
    let native_weight = if native.is_some() {
        Some(
            resolve_css_font_weight(style.typography.native_label_weight(), 400)
                .ok_or_else(|| unsupported("zenuml font weight"))?,
        )
    } else {
        None
    };
    let title_weight = if native.is_some() {
        Some(
            resolve_css_font_weight(style.typography.native_title_font().1, 400)
                .ok_or_else(|| unsupported("zenuml font weight"))?,
        )
    } else {
        Some(600)
    };

    let base_family_css = style.typography.css_family();
    work_meter.charge_emit_work(1 + base_family_css.len().div_ceil(32))?;
    let base_stack = parse_validated_font_stack(base_family_css.as_ref())?;
    let title_family_css = if native.is_some() {
        let family = style.typography.native_title_font().0;
        work_meter.charge_emit_work(1 + family.len().div_ceil(32))?;
        family
    } else {
        base_family_css.as_ref()
    };
    let title_stack = if native.is_some() {
        Some(parse_validated_font_stack(title_family_css)?)
    } else {
        None
    };
    let creation_names = layout
        .creations
        .iter()
        .map(|creation| creation.participant.name.as_str())
        .collect::<HashSet<_>>();
    let mut needs_emoji_font = false;
    for participant in layout
        .participants
        .iter()
        .filter(|participant| !creation_names.contains(participant.name.as_str()))
        .chain(
            layout
                .creations
                .iter()
                .map(|creation| &creation.participant),
        )
    {
        work_meter.charge_emit_work(1)?;
        if !participant.is_starter && participant.emoji.is_some() {
            needs_emoji_font = true;
        }
    }
    let emoji_stack = if needs_emoji_font {
        Some(parse_validated_font_stack(EMOJI_FONT_FAMILY)?)
    } else {
        None
    };

    let base_families = collect_families(&base_stack)?;
    let title_families_owned = title_stack.as_ref().map(collect_families).transpose()?;
    let title_families = title_families_owned
        .as_deref()
        .unwrap_or(base_families.as_slice());
    let emoji_families_owned = emoji_stack.as_ref().map(collect_families).transpose()?;
    let emoji_families = emoji_families_owned.as_deref().unwrap_or(&[]);

    let title = resolve_zenuml_title(model, diagram_title);
    let retained = RetainedText::prepare(layout, title, work_meter)?;

    let ctx = SceneCtx {
        style,
        native,
        palette: &palette,
        measurer,
        work_meter,
        ox: content_left,
        oy: header_y,
        vertical_scale,
        base_css: base_family_css.as_ref(),
        base_families: &base_families,
        title_css: title_family_css,
        title_families,
        emoji_families,
        native_weight,
        title_weight,
    };

    let mut groups: Vec<PositionedGroup<'_>> = Vec::new();
    emit_frame(
        &mut groups,
        &ctx,
        view_width,
        view_height,
        retained.title.as_deref(),
    )?;

    if let Some(surface_fill) = palette.fragment_surface_fill {
        let mut fragments = layout.fragments.iter().collect::<Vec<_>>();
        fragments.sort_by_key(|fragment| fragment.depth);
        for (index, fragment) in fragments.into_iter().enumerate() {
            work_meter.charge_emit_work(1)?;
            let bounds = rect(
                ctx.ox + fragment.x + 0.5,
                ctx.oy + fragment.y + 0.5,
                fragment.width - 1.0,
                fragment.height - 1.0,
            )?;
            let mut group =
                PositionedGroup::new(format!("fragment-surface-{index}"), SceneRole::Cluster);
            group.push(SceneItem::Rect(SceneRect {
                bounds: scene_box(bounds),
                radius: palette.fragment_radius,
                paint: ScenePaint {
                    fill: Some(surface_fill),
                    stroke: None,
                },
            }));
            groups.push(group);
        }
    }

    for (index, participant_group) in layout.groups.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        emit_participant_group(&mut groups, &ctx, index, participant_group)?;
    }

    if let Some(shadows) = shadows
        && shadows.layer_count() > 0
    {
        for (index, participant) in layout
            .participants
            .iter()
            .filter(|participant| !creation_names.contains(participant.name.as_str()))
            .chain(
                layout
                    .creations
                    .iter()
                    .map(|creation| &creation.participant),
            )
            .enumerate()
        {
            work_meter.charge_emit_work(1)?;
            let surface = rect(
                ctx.ox + participant.x - participant.width / 2.0 + 1.0,
                ctx.oy + participant.y + 1.0,
                participant.width - 2.0,
                participant.height - 2.0,
            )?;
            let mut group =
                PositionedGroup::new(format!("participant-depth-{index}"), SceneRole::Depth);
            for shadow_rect in shadows.rectangles(scene_box(surface), palette.actor_radius) {
                group.push(SceneItem::Rect(shadow_rect));
            }
            groups.push(group);
        }
    }

    for (index, lifeline) in layout.lifelines.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        if let Some(stroke) = palette.lifeline_stroke {
            // `svg.rs` sets `stroke-dasharray="5,5" stroke-dashoffset="5"`, which begins with a
            // 5px gap; shifting `top_y` forward by 5px matches the exact rendered dash spans.
            let start_y = lifeline.top_y + 5.0;
            if lifeline.bottom_y > start_y {
                let mut group = PositionedGroup::new(format!("lifeline-{index}"), SceneRole::Edge);
                let x = ctx.ox + lifeline.x + 0.5;
                group.line(
                    [x, ctx.oy + start_y],
                    [x, ctx.oy + lifeline.bottom_y],
                    stroke,
                );
                groups.push(group);
            }
        }
    }

    for (index, participant) in layout.participants.iter().enumerate() {
        if creation_names.contains(participant.name.as_str()) {
            continue;
        }
        work_meter.charge_emit_work(1)?;
        emit_participant(
            &mut groups,
            &ctx,
            "participant",
            index,
            participant,
            retained.participant_stereotypes[index].as_deref(),
        )?;
    }

    for (index, occurrence) in layout.occurrences.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        let bounds = rect(
            ctx.ox + occurrence.x + 1.0,
            ctx.oy + occurrence.y + 1.0,
            occurrence.width - 2.0,
            occurrence.height - 2.0,
        )?;
        let mut group = PositionedGroup::new(format!("occurrence-{index}"), SceneRole::Activation);
        group.push(SceneItem::Rect(SceneRect {
            bounds: scene_box(bounds),
            radius: 1.0,
            paint: ScenePaint {
                fill: palette.occurrence_fill,
                stroke: palette.occurrence_stroke,
            },
        }));
        groups.push(group);
    }

    for (index, creation) in layout.creations.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        emit_participant(
            &mut groups,
            &ctx,
            "creation-participant",
            index,
            &creation.participant,
            retained.creation_stereotypes[index].as_deref(),
        )?;
    }

    for (index, message) in layout.messages.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        emit_message(
            &mut groups,
            &ctx,
            index,
            message,
            &retained.message_labels[index],
        )?;
    }

    for (index, call) in layout.self_calls.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        emit_self_call(
            &mut groups,
            &ctx,
            index,
            call,
            &retained.self_call_labels[index],
        )?;
    }

    for (index, creation) in layout.creations.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        emit_creation(&mut groups, &ctx, index, creation)?;
    }

    for (index, returned) in layout.returns.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        emit_return(
            &mut groups,
            &ctx,
            index,
            returned,
            &retained.return_labels[index],
        )?;
    }

    let mut section_inners = retained.section_inners.iter();
    for (index, fragment) in layout.fragments.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        emit_fragment(
            &mut groups,
            &ctx,
            index,
            fragment,
            retained.fragment_labels[index].as_deref(),
            &mut section_inners,
        )?;
    }

    for (index, divider) in layout.dividers.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        emit_divider(
            &mut groups,
            &ctx,
            index,
            divider,
            &retained.divider_labels[index],
        )?;
    }

    for (index, comment) in layout.comments.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        let lines = &retained.comment_lines[index];
        if lines.is_empty() {
            continue;
        }
        let base_font = ctx.base_font(14.0, palette.comment_text, native_weight);
        let mut comment_font =
            apply_authored_text_style(base_font, &comment.style, base_font.weight.unwrap_or(400))?;
        if let Some(opacity) = palette.comment_opacity {
            comment_font.fill = opacity_color(comment_font.fill, opacity)?;
        }
        let line_step = 20.0 * ctx.vertical_scale;
        let mut group = PositionedGroup::new(format!("comment-{index}"), SceneRole::Note);
        for (line_index, text) in lines {
            work_meter.charge_emit_work(1)?;
            let y = ctx.oy + comment.y + *line_index as f64 * line_step;
            push_text(
                &mut group,
                text,
                [ctx.ox + comment.x, y],
                SceneTextAnchor::Start,
                SceneTextBaseline::Alphabetic,
                comment_font,
                ctx.measurer,
            )?;
        }
        groups.push(group);
    }

    with_scene(
        &groups,
        scene_viewport,
        SceneMetadata {
            title,
            description: None,
        },
        work_meter,
        visit,
    )
}

#[derive(Clone, Copy)]
struct FontSpec<'a> {
    css: &'a str,
    families: &'a [SceneFontFamily<'a>],
    size: f64,
    weight: Option<u16>,
    style: FontStyle,
    fill: SceneColor,
}

struct SceneCtx<'a> {
    style: &'a ZenumlSourceStyle,
    native: Option<&'a ZenumlNativeStyle>,
    palette: &'a ZenumlPalette,
    measurer: &'a dyn TextMeasurer,
    work_meter: &'a OperationWorkMeter,
    ox: f64,
    oy: f64,
    vertical_scale: f64,
    base_css: &'a str,
    base_families: &'a [SceneFontFamily<'a>],
    title_css: &'a str,
    title_families: &'a [SceneFontFamily<'a>],
    emoji_families: &'a [SceneFontFamily<'a>],
    native_weight: Option<u16>,
    title_weight: Option<u16>,
}

impl<'a> SceneCtx<'a> {
    fn base_font(&self, source_size: f64, color: SceneColor, weight: Option<u16>) -> FontSpec<'a> {
        FontSpec {
            css: self.base_css,
            families: self.base_families,
            size: self.style.typography.size(source_size),
            weight,
            style: FontStyle::Normal,
            fill: color,
        }
    }

    fn title_font(&self) -> FontSpec<'a> {
        FontSpec {
            css: self.title_css,
            families: self.title_families,
            size: self.style.typography.size(16.0),
            weight: self.title_weight,
            style: FontStyle::Normal,
            fill: self.palette.title_fill,
        }
    }

    fn emoji_font(&self) -> FontSpec<'a> {
        FontSpec {
            css: EMOJI_FONT_FAMILY,
            families: self.emoji_families,
            size: self.style.typography.size(16.0),
            weight: self.native_weight,
            style: FontStyle::Normal,
            fill: self.palette.emoji_text,
        }
    }

    fn connector_stroke(&self, dash: Option<[f64; 2]>) -> Option<SceneStroke> {
        self.palette.connector_color.map(|color| SceneStroke {
            color,
            width: self.palette.connector_width,
            dash,
            line_cap: SceneLineCap::Butt,
            line_join: SceneLineJoin::Miter,
        })
    }

    fn round_connector_stroke(&self) -> Option<SceneStroke> {
        self.palette.connector_color.map(|color| SceneStroke {
            color,
            width: self.palette.connector_width,
            dash: None,
            line_cap: SceneLineCap::Round,
            line_join: SceneLineJoin::Miter,
        })
    }
}

struct ZenumlPalette {
    frame_outer_fill: Option<SceneColor>,
    frame_outer_stroke: Option<SceneStroke>,
    frame_inner_fill: Option<SceneColor>,
    frame_outer_radius: f64,
    frame_inner_radius: f64,
    frame_header_line: Option<SceneStroke>,
    title_fill: SceneColor,
    actor_fill: Option<SceneColor>,
    actor_stroke: Option<SceneStroke>,
    actor_radius: f64,
    actor_text: SceneColor,
    actor_icon_color: Option<SceneColor>,
    emoji_text: SceneColor,
    lifeline_stroke: Option<SceneStroke>,
    connector_color: Option<SceneColor>,
    connector_width: f64,
    message_text: SceneColor,
    return_icon_fill: Option<SceneColor>,
    occurrence_fill: Option<SceneColor>,
    occurrence_stroke: Option<SceneStroke>,
    group_fill: Option<SceneColor>,
    group_stroke: Option<SceneStroke>,
    group_radius: f64,
    group_title_fill: Option<SceneColor>,
    group_title_text: SceneColor,
    fragment_surface_fill: Option<SceneColor>,
    fragment_border_stroke: Option<SceneStroke>,
    fragment_radius: f64,
    fragment_header_fill: Option<SceneColor>,
    fragment_label_text: SceneColor,
    fragment_icon_stroked: Option<SceneColor>,
    fragment_icon_filled: Option<SceneColor>,
    fragment_text: SceneColor,
    fragment_separator_stroke: Option<SceneStroke>,
    section_bg_fill: Option<SceneColor>,
    section_kw_text: SceneColor,
    divider_line_stroke: Option<SceneStroke>,
    divider_bg_fill: Option<SceneColor>,
    divider_bg_stroke: Option<SceneStroke>,
    divider_text: SceneColor,
    comment_text: SceneColor,
    comment_opacity: Option<f64>,
    seq_badge_fill: Option<SceneColor>,
    seq_number_text: SceneColor,
}

impl ZenumlPalette {
    fn resolve(style: &ZenumlSourceStyle, native: Option<&ZenumlNativeStyle>) -> Result<Self> {
        if let Some(native) = native {
            let w = native.form.stroke_width;
            let border = theme_color(native.border);
            let connector = theme_color(native.connector);
            let guide = theme_color(native.guide);
            let primary = theme_color(native.primary);
            let container = theme_color(native.container);
            let emphasis = theme_color(native.emphasis);
            let emphasis_text = theme_color(native.emphasis_text);
            return Ok(Self {
                frame_outer_fill: None,
                frame_outer_stroke: Some(SceneStroke::new(border, w)),
                frame_inner_fill: None,
                frame_outer_radius: native.form.container_radius,
                frame_inner_radius: (native.form.container_radius - 1.0).max(0.0),
                frame_header_line: Some(SceneStroke::new(border, w)),
                title_fill: theme_color(native.title),
                actor_fill: Some(theme_color(native.actor)),
                actor_stroke: Some(SceneStroke::new(border, w)),
                actor_radius: native.form.radius,
                actor_text: primary,
                actor_icon_color: Some(primary),
                emoji_text: primary,
                lifeline_stroke: Some(SceneStroke {
                    dash: Some([5.0, 5.0]),
                    ..SceneStroke::new(guide, 1.0)
                }),
                connector_color: Some(connector),
                connector_width: native.form.connector_width,
                message_text: primary,
                return_icon_fill: Some(primary),
                occurrence_fill: Some(emphasis),
                occurrence_stroke: Some(SceneStroke::new(connector, w)),
                group_fill: Some(container),
                group_stroke: Some(SceneStroke {
                    dash: Some([4.0, 3.0]),
                    ..SceneStroke::new(border, w)
                }),
                group_radius: native.form.container_radius,
                group_title_fill: Some(container),
                group_title_text: primary,
                fragment_surface_fill: Some(container),
                fragment_border_stroke: Some(SceneStroke::new(border, w)),
                fragment_radius: native.form.container_radius,
                fragment_header_fill: Some(emphasis),
                fragment_label_text: emphasis_text,
                fragment_icon_stroked: Some(emphasis_text),
                fragment_icon_filled: Some(emphasis_text),
                fragment_text: primary,
                fragment_separator_stroke: Some(SceneStroke::new(guide, 1.0)),
                section_bg_fill: Some(container),
                section_kw_text: primary,
                divider_line_stroke: Some(SceneStroke::new(border, w)),
                divider_bg_fill: Some(theme_color(native.callout)),
                divider_bg_stroke: Some(SceneStroke::new(border, w)),
                divider_text: theme_color(native.callout_text),
                comment_text: theme_color(native.muted),
                comment_opacity: None,
                seq_badge_fill: Some(connector),
                seq_number_text: theme_color(native.number_text),
            });
        }

        let border = style.color("borderColor", "#666");
        let background = style.color("backgroundColor", "#fff");
        let text = style.color("messageTextColor", style.color("textColor", "#222"));
        let actor_text = style.color("actorTextColor", "#222");
        let note_border = style.color("noteBorderColor", "#aa3");
        let fragment_header_text = style.color("fragmentTextColor", "#000");
        let fragment_icon_css = style
            .configured_color("fragmentTextColor")
            .or_else(|| style.configured_color("textColor"))
            .unwrap_or("#000");
        let (frame_outer_fill, frame_outer_stroke, frame_inner_fill) = if style.transparent_frame()
        {
            (None, stroke_opt(border, 2.0)?, None)
        } else {
            (fill(border)?, None, fill(background)?)
        };

        Ok(Self {
            frame_outer_fill,
            frame_outer_stroke,
            frame_inner_fill,
            frame_outer_radius: 4.0,
            frame_inner_radius: 3.0,
            frame_header_line: stroke_opt(border, 1.0)?,
            title_fill: ink(style.color(
                "titleTextColor",
                style.color("textColor", ZENUML_DEFAULT_TITLE_FILL),
            ))?,
            actor_fill: fill(style.color("actorBackgroundColor", "#fff"))?,
            actor_stroke: stroke_opt(style.color("actorBorderColor", "#666"), 2.0)?,
            actor_radius: 3.0,
            actor_text: ink(actor_text)?,
            actor_icon_color: fill(actor_text)?,
            emoji_text: SceneColor {
                red: 0.0,
                green: 0.0,
                blue: 0.0,
                alpha: 1.0,
            },
            lifeline_stroke: dashed_stroke_opt(
                style.color("lifelineColor", style.color("lineColor", "#666")),
                1.0,
                [5.0, 5.0],
            )?,
            connector_color: fill(
                style.color("messageLineColor", style.color("lineColor", "#000")),
            )?,
            connector_width: 2.0,
            message_text: ink(text)?,
            return_icon_fill: fill(text)?,
            occurrence_fill: fill(style.color("activationBackgroundColor", "#dedede"))?,
            occurrence_stroke: stroke_opt(style.color("activationBorderColor", "#666"), 2.0)?,
            group_fill: None,
            group_stroke: dashed_stroke_opt(
                style.color("groupBorderColor", "#666"),
                1.0,
                [4.0, 3.0],
            )?,
            group_radius: 0.0,
            group_title_fill: fill(style.color("groupBackgroundColor", "#fff"))?,
            group_title_text: ink(style.color("groupTextColor", "#222"))?,
            fragment_surface_fill: None,
            fragment_border_stroke: stroke_opt(
                style.color("fragmentBorderColor", style.color("borderColor", "#666")),
                1.0,
            )?,
            fragment_radius: 4.0,
            fragment_header_fill: fill(style.color("mutedSurfaceColor", "#dedede"))?
                .map(|color| opacity_color(color, 0.498))
                .transpose()?,
            fragment_label_text: ink(fragment_header_text)?,
            fragment_icon_stroked: fill(fragment_icon_css)?,
            fragment_icon_filled: fill(fragment_header_text)?,
            fragment_text: ink(style.color("fragmentTextColor", style.color("textColor", "#000")))?,
            fragment_separator_stroke: stroke_opt(style.color("borderColor", "#e5e7eb"), 1.0)?,
            section_bg_fill: fill(background)?,
            section_kw_text: ink(style.color("textColor", "#222"))?,
            divider_line_stroke: stroke_opt(note_border, 1.0)?,
            divider_bg_fill: fill(style.color("noteBackgroundColor", "#fff5ad"))?,
            divider_bg_stroke: stroke_opt(note_border, 1.0)?,
            divider_text: ink(style.color("noteTextColor", "#333"))?,
            comment_text: ink(style.color("subtleTextColor", "#333"))?,
            comment_opacity: Some(0.5),
            seq_badge_fill: None,
            seq_number_text: ink(style.color(
                "sequenceNumberTextColor",
                style.color("subtleTextColor", "#6b7280"),
            ))?,
        })
    }
}

struct RetainedText {
    title: Option<String>,
    participant_stereotypes: Vec<Option<String>>,
    creation_stereotypes: Vec<Option<String>>,
    message_labels: Vec<String>,
    self_call_labels: Vec<String>,
    return_labels: Vec<String>,
    fragment_labels: Vec<Option<String>>,
    section_inners: Vec<String>,
    divider_labels: Vec<String>,
    comment_lines: Vec<Vec<(usize, String)>>,
}

impl RetainedText {
    fn prepare(
        layout: &ZenumlDiagramLayout,
        title: Option<&str>,
        work_meter: &OperationWorkMeter,
    ) -> Result<Self> {
        let title = if let Some(title) = title {
            work_meter.charge_emit_work(1 + title.len().div_ceil(32))?;
            Some(resolve_zenuml_emojis_in_text(title))
        } else {
            None
        };

        let mut participant_stereotypes = Vec::with_capacity(layout.participants.len());
        for participant in &layout.participants {
            work_meter.charge_emit_work(1)?;
            participant_stereotypes.push(format_stereotype(
                participant.stereotype.as_deref(),
                work_meter,
            )?);
        }

        let mut creation_stereotypes = Vec::with_capacity(layout.creations.len());
        for creation in &layout.creations {
            work_meter.charge_emit_work(1)?;
            creation_stereotypes.push(format_stereotype(
                creation.participant.stereotype.as_deref(),
                work_meter,
            )?);
        }

        let mut message_labels = Vec::with_capacity(layout.messages.len());
        for message in &layout.messages {
            work_meter.charge_emit_work(1 + message.label.len().div_ceil(32))?;
            message_labels.push(resolve_zenuml_emojis_in_text(&message.label));
        }

        let mut self_call_labels = Vec::with_capacity(layout.self_calls.len());
        for call in &layout.self_calls {
            let trimmed = call.label.trim();
            work_meter.charge_emit_work(1 + trimmed.len().div_ceil(32))?;
            self_call_labels.push(resolve_zenuml_emojis_in_text(trimmed));
        }

        let mut return_labels = Vec::with_capacity(layout.returns.len());
        for returned in &layout.returns {
            work_meter.charge_emit_work(1 + returned.label.len().div_ceil(32))?;
            return_labels.push(resolve_zenuml_emojis_in_text(&returned.label));
        }

        let mut fragment_labels = Vec::with_capacity(layout.fragments.len());
        let mut section_inners = Vec::new();
        for fragment in &layout.fragments {
            work_meter.charge_emit_work(1)?;
            if fragment.label.is_empty() {
                fragment_labels.push(None);
            } else {
                work_meter.charge_emit_work(fragment.label.len().div_ceil(32))?;
                fragment_labels.push(Some(resolve_zenuml_emojis_in_text(&fragment.label)));
            }
            for section in fragment.sections.iter().skip(1) {
                work_meter.charge_emit_work(1)?;
                if let Some(inner) = &section.inner_label {
                    work_meter.charge_emit_work(inner.len().div_ceil(32))?;
                    section_inners.push(resolve_zenuml_emojis_in_text(inner));
                }
            }
        }

        let mut divider_labels = Vec::with_capacity(layout.dividers.len());
        for divider in &layout.dividers {
            let trimmed = divider
                .label
                .trim()
                .trim_start_matches('=')
                .trim_end_matches('=')
                .trim();
            work_meter.charge_emit_work(1 + trimmed.len().div_ceil(32))?;
            divider_labels.push(resolve_zenuml_emojis_in_text(trimmed));
        }

        let mut comment_lines = Vec::with_capacity(layout.comments.len());
        for comment in &layout.comments {
            comment_lines.push(decode_plain_comment_lines(&comment.text, work_meter)?);
        }

        Ok(Self {
            title,
            participant_stereotypes,
            creation_stereotypes,
            message_labels,
            self_call_labels,
            return_labels,
            fragment_labels,
            section_inners,
            divider_labels,
            comment_lines,
        })
    }
}

fn format_stereotype(
    stereotype: Option<&str>,
    work_meter: &OperationWorkMeter,
) -> Result<Option<String>> {
    let Some(stereotype) = stereotype else {
        return Ok(None);
    };
    work_meter.charge_emit_work(stereotype.len().div_ceil(32))?;
    Ok(Some(format!("«{stereotype}»")))
}

fn emit_frame<'a>(
    groups: &mut Vec<PositionedGroup<'a>>,
    ctx: &SceneCtx<'a>,
    view_width: f64,
    view_height: f64,
    title: Option<&'a str>,
) -> Result<()> {
    let mut frame = PositionedGroup::new("frame", SceneRole::Cluster);
    if ctx.palette.frame_outer_fill.is_some() || ctx.palette.frame_outer_stroke.is_some() {
        let outer = rect(0.0, 0.0, view_width, view_height)?;
        frame.push(SceneItem::Rect(SceneRect {
            bounds: scene_box(outer),
            radius: ctx.palette.frame_outer_radius,
            paint: ScenePaint {
                fill: ctx.palette.frame_outer_fill,
                stroke: ctx.palette.frame_outer_stroke,
            },
        }));
    }
    if let Some(inner_fill) = ctx.palette.frame_inner_fill {
        let inner = rect(1.0, 1.0, view_width - 2.0, view_height - 2.0)?;
        frame.push(SceneItem::Rect(SceneRect {
            bounds: scene_box(inner),
            radius: ctx.palette.frame_inner_radius,
            paint: ScenePaint {
                fill: Some(inner_fill),
                stroke: None,
            },
        }));
    }
    if let Some(stroke) = ctx.palette.frame_header_line {
        let line_y = ctx.oy - 0.5;
        frame.line([1.0, line_y], [view_width - 1.0, line_y], stroke);
    }
    groups.push(frame);

    if let Some(title) = title {
        let mut title_group = PositionedGroup::new("frame-title", SceneRole::Annotation);
        push_text(
            &mut title_group,
            title,
            [5.0, (ctx.oy - 0.5) / 2.0],
            SceneTextAnchor::Start,
            SceneTextBaseline::Central,
            ctx.title_font(),
            ctx.measurer,
        )?;
        groups.push(title_group);
    }
    Ok(())
}

fn emit_participant_group<'a>(
    groups: &mut Vec<PositionedGroup<'a>>,
    ctx: &SceneCtx<'a>,
    index: usize,
    participant_group: &'a ZenumlGroupLayout,
) -> Result<()> {
    let rect_x = participant_group.x - 0.5;
    let rect_y = participant_group.y - 2.0 * ctx.vertical_scale;
    let outline = rect(
        ctx.ox + rect_x,
        ctx.oy + rect_y,
        participant_group.width + 1.0,
        participant_group.height + 1.5 * ctx.vertical_scale,
    )?;
    let mut group = PositionedGroup::new(format!("group-{index}"), SceneRole::Cluster);
    group.push(SceneItem::Rect(SceneRect {
        bounds: scene_box(outline),
        radius: ctx.palette.group_radius,
        paint: ScenePaint {
            fill: ctx.palette.group_fill,
            stroke: ctx.palette.group_stroke,
        },
    }));
    if !participant_group.name.is_empty() {
        let title_bg = rect(
            ctx.ox + participant_group.x + 0.5,
            ctx.oy + rect_y + 0.5,
            participant_group.width - 1.0,
            19.5 * ctx.vertical_scale,
        )?;
        if let Some(bg_fill) = ctx.palette.group_title_fill {
            group.push(SceneItem::Rect(SceneRect {
                bounds: scene_box(title_bg),
                radius: 0.0,
                paint: ScenePaint {
                    fill: Some(bg_fill),
                    stroke: None,
                },
            }));
        }
        let weight = if ctx.native.is_some() {
            ctx.native_weight
        } else {
            Some(400)
        };
        push_text(
            &mut group,
            &participant_group.name,
            [
                ctx.ox + participant_group.x + participant_group.width / 2.0,
                ctx.oy + participant_group.y + 10.0 * ctx.vertical_scale,
            ],
            SceneTextAnchor::Middle,
            SceneTextBaseline::Middle,
            ctx.base_font(13.0, ctx.palette.group_title_text, weight),
            ctx.measurer,
        )?;
    }
    groups.push(group);
    Ok(())
}

fn emit_participant<'a>(
    groups: &mut Vec<PositionedGroup<'a>>,
    ctx: &SceneCtx<'a>,
    prefix: &str,
    index: usize,
    participant: &'a ZenumlParticipantLayout,
    stereotype_text: Option<&'a str>,
) -> Result<()> {
    let box_rect = rect(
        ctx.ox + participant.x - participant.width / 2.0 + 1.0,
        ctx.oy + participant.y + 1.0,
        participant.width - 2.0,
        participant.height - 2.0,
    )?;
    let custom_fill = participant
        .color
        .as_deref()
        .map(|raw| {
            let color = if raw.starts_with('#') {
                Cow::Borrowed(raw)
            } else {
                Cow::Owned(format!("#{raw}"))
            };
            fill(color.as_ref())
        })
        .transpose()?;
    let box_fill = custom_fill.unwrap_or(ctx.palette.actor_fill);

    let mut box_group = PositionedGroup::new(format!("{prefix}-{index}"), SceneRole::Node);
    box_group.push(SceneItem::Rect(SceneRect {
        bounds: scene_box(box_rect),
        radius: ctx.palette.actor_radius,
        paint: ScenePaint {
            fill: box_fill,
            stroke: ctx.palette.actor_stroke,
        },
    }));
    groups.push(box_group);

    if participant.is_starter {
        emit_participant_icon(
            groups,
            ctx,
            format!("{prefix}-{index}-icon"),
            "actor",
            participant.x - 14.0 * ctx.vertical_scale,
            participant.y + 8.0 * ctx.vertical_scale,
        )?;
        return Ok(());
    }

    let text_y = participant.y + participant.height / 2.0 - 0.25 * ctx.vertical_scale;
    let label_y = if participant.stereotype.is_some() {
        text_y + 8.0 * ctx.vertical_scale
    } else {
        text_y
    };
    let icon = participant
        .participant_type
        .as_deref()
        .and_then(zenuml_participant_icon_key);
    let emoji = participant
        .emoji
        .as_deref()
        .map(|shortcode| zenuml_emoji_unicode(shortcode).unwrap_or(shortcode));

    let mut text_x = participant.x;
    let mut text_anchor = SceneTextAnchor::Middle;
    let mut emoji_x = None;

    if let Some(icon_key) = icon {
        let emoji_extra = if emoji.is_some() {
            20.0 * ctx.vertical_scale
        } else {
            0.0
        };
        let group_width = 44.0 * ctx.vertical_scale + participant.label_width + emoji_extra;
        let group_x = participant.x - group_width / 2.0;
        let icon_x = group_x + 4.0 * ctx.vertical_scale;
        let icon_y = participant.y
            + (participant.height - 24.0 * ctx.vertical_scale) / 2.0
            + if icon_key == "boundary" {
                2.75 * ctx.vertical_scale
            } else {
                0.0
            };
        emit_participant_icon(
            groups,
            ctx,
            format!("{prefix}-{index}-icon"),
            icon_key,
            icon_x,
            icon_y,
        )?;
        if emoji.is_some() {
            let ex = icon_x + 28.0 * ctx.vertical_scale;
            emoji_x = Some(ex);
            text_x = ex + 24.0 * ctx.vertical_scale;
        } else {
            text_x = group_x + 36.0 * ctx.vertical_scale;
        }
        text_anchor = SceneTextAnchor::Start;
    } else if emoji.is_some() {
        let group_width = 28.0 * ctx.vertical_scale + participant.label_width;
        let inner_width = participant
            .stereotype_width
            .unwrap_or_default()
            .max(group_width);
        let group_x = participant.x - inner_width / 2.0;
        emoji_x = Some(group_x);
        text_x = group_x + 24.0 * ctx.vertical_scale;
        text_anchor = SceneTextAnchor::Start;
    }

    if !participant.label.is_empty() && participant.name.contains(':') {
        // `svg.rs` emits `lengthAdjust="spacing"`, whereas `PaintScene` only encodes
        // `lengthAdjust="spacingAndGlyphs"`.
        return Err(unsupported("zenuml spacing-adjusted participant label"));
    }

    if emoji.is_none() && stereotype_text.is_none() && participant.label.is_empty() {
        return Ok(());
    }

    let mut label_group = PositionedGroup::new(format!("{prefix}-{index}-label"), SceneRole::Node);
    if let (Some(emoji), Some(ex)) = (emoji, emoji_x) {
        push_text(
            &mut label_group,
            emoji,
            [ctx.ox + ex, ctx.oy + label_y],
            SceneTextAnchor::Start,
            SceneTextBaseline::Central,
            ctx.emoji_font(),
            ctx.measurer,
        )?;
    }
    if let Some(stereotype_text) = stereotype_text {
        let stereotype_x = if icon.is_some() {
            text_x + participant.label_width / 2.0
        } else {
            participant.x
        };
        push_text(
            &mut label_group,
            stereotype_text,
            [
                ctx.ox + stereotype_x,
                ctx.oy + text_y - 8.0 * ctx.vertical_scale,
            ],
            SceneTextAnchor::Middle,
            SceneTextBaseline::Central,
            ctx.base_font(16.0, ctx.palette.actor_text, ctx.native_weight),
            ctx.measurer,
        )?;
    }
    if !participant.label.is_empty() {
        push_text(
            &mut label_group,
            &participant.label,
            [ctx.ox + text_x, ctx.oy + label_y],
            text_anchor,
            SceneTextBaseline::Central,
            ctx.base_font(16.0, ctx.palette.actor_text, ctx.native_weight),
            ctx.measurer,
        )?;
    }
    groups.push(label_group);
    Ok(())
}

fn emit_participant_icon<'a>(
    groups: &mut Vec<PositionedGroup<'a>>,
    ctx: &SceneCtx<'a>,
    id: String,
    key: &str,
    x: f64,
    y: f64,
) -> Result<()> {
    let (svg, max_dim, stroke_widths): (&str, f64, &[f64]) = match key {
        "actor" => (
            include_str!("../../assets/zenuml/actor.svg"),
            24.0,
            &[1.0, 1.0],
        ),
        "boundary" => (
            include_str!("../../assets/zenuml/boundary.svg"),
            101.0,
            &[4.0, 4.0, 4.0],
        ),
        "control" => (
            include_str!("../../assets/zenuml/control.svg"),
            86.0,
            &[4.98203, 6.0],
        ),
        "entity" => (
            include_str!("../../assets/zenuml/entity.svg"),
            80.0,
            &[4.98203, 4.0],
        ),
        _ => return Err(unsupported("zenuml embedded participant icon")),
    };
    let Some(color) = ctx.palette.actor_icon_color else {
        return Ok(());
    };
    let paths = extract_svg_path_ds(svg)?;
    if paths.len() != stroke_widths.len() {
        return Err(unsupported("zenuml icon path"));
    }
    let scale = 24.0 * ctx.vertical_scale / max_dim;
    let mut group = PositionedGroup::new(id, SceneRole::Node)
        .with_effects(scale_translate_effects(scale, ctx.ox + x, ctx.oy + y));
    for (d, &width) in paths.into_iter().zip(stroke_widths) {
        let commands = bez_path_to_commands(d, ctx.work_meter)?;
        group.path(
            commands,
            ScenePaint {
                fill: None,
                stroke: Some(SceneStroke::new(color, width)),
            },
        );
    }
    groups.push(group);
    Ok(())
}

fn emit_message<'a>(
    groups: &mut Vec<PositionedGroup<'a>>,
    ctx: &SceneCtx<'a>,
    index: usize,
    message: &'a ZenumlMessageLayout,
    label_text: &'a str,
) -> Result<()> {
    let left_to_right = message.from_x < message.to_x;
    let from_x = if left_to_right {
        message.from_x + 1.0
    } else {
        message.from_x
    };
    let to_x = if left_to_right {
        message.to_x
    } else {
        message.to_x + 1.0
    };
    let direction = if left_to_right { 1.0 } else { -1.0 };
    let label_x = (message.from_x + message.to_x) / 2.0 - direction * 3.5 + 0.5;
    let label_y = message.y - 3.5;
    let line_y = message.y - 0.5;
    let dash = (message.arrow_style == ZenumlArrowStyle::Dashed).then_some([6.0, 4.0]);

    let mut edge = PositionedGroup::new(format!("message-{index}"), SceneRole::Edge);
    if let Some(stroke) = ctx.connector_stroke(dash) {
        edge.line(
            [ctx.ox + from_x, ctx.oy + line_y],
            [ctx.ox + to_x, ctx.oy + line_y],
            stroke,
        );
    }
    emit_message_arrowhead(
        &mut edge,
        ctx,
        ctx.ox + to_x,
        ctx.oy + line_y,
        message.is_reverse,
        message.arrow_style == ZenumlArrowStyle::Solid,
    );
    groups.push(edge);

    if !label_text.is_empty() || !message.number.is_empty() {
        let base_font = ctx.base_font(14.0, ctx.palette.message_text, ctx.native_weight);
        let font =
            apply_authored_text_style(base_font, &message.style, base_font.weight.unwrap_or(400))?;
        let mut label_group =
            PositionedGroup::new(format!("message-{index}-label"), SceneRole::EdgeLabel);
        if !label_text.is_empty() {
            push_text(
                &mut label_group,
                label_text,
                [ctx.ox + label_x, ctx.oy + label_y],
                SceneTextAnchor::Middle,
                SceneTextBaseline::Alphabetic,
                font,
                ctx.measurer,
            )?;
        }
        emit_number_badge(
            &mut label_group,
            ctx,
            &message.number,
            ctx.ox + from_x.min(to_x) - 4.0,
            ctx.oy + label_y,
            false,
        )?;
        groups.push(label_group);
    }
    Ok(())
}

fn emit_self_call<'a>(
    groups: &mut Vec<PositionedGroup<'a>>,
    ctx: &SceneCtx<'a>,
    index: usize,
    call: &'a ZenumlSelfCallLayout,
    label_text: &'a str,
) -> Result<()> {
    let asynchronous = call.arrow_style == ZenumlArrowStyle::Open;
    let label_y = call.y + (if asynchronous { 15.0 } else { 12.0 }) * ctx.vertical_scale;
    let svg_x = call.x + 1.0;
    let svg_y = call.y + (if asynchronous { 20.0 } else { 14.0 }) * ctx.vertical_scale;
    let path_end_x = if asynchronous { 1.0 } else { 14.0 };
    let arrow_tx = if asynchronous { 0.0 } else { 7.0 };

    let mut edge =
        PositionedGroup::new(format!("self-call-{index}"), SceneRole::Edge).with_effects(
            scale_translate_effects(ctx.vertical_scale, ctx.ox + svg_x, ctx.oy + svg_y),
        );
    if let Some(stroke) = ctx.connector_stroke(None) {
        edge.path(
            vec![
                ScenePathCommand::MoveTo([0.0, 2.0]),
                ScenePathCommand::LineTo([26.0, 2.0]),
                ScenePathCommand::QuadTo {
                    control: [28.0, 2.0],
                    end: [28.0, 4.0],
                },
                ScenePathCommand::LineTo([28.0, 13.0]),
                ScenePathCommand::QuadTo {
                    control: [28.0, 15.0],
                    end: [26.0, 15.0],
                },
                ScenePathCommand::LineTo([path_end_x, 15.0]),
            ],
            ScenePaint {
                fill: None,
                stroke: Some(stroke),
            },
        );
    }
    emit_local_arrow_glyph(&mut edge, ctx, arrow_tx, 10.5, true, !asynchronous);
    groups.push(edge);

    if !label_text.is_empty() || !call.number.is_empty() {
        let base_font = ctx.base_font(14.0, ctx.palette.message_text, ctx.native_weight);
        let font =
            apply_authored_text_style(base_font, &call.style, base_font.weight.unwrap_or(400))?;
        let mut label_group =
            PositionedGroup::new(format!("self-call-{index}-label"), SceneRole::EdgeLabel);
        if !label_text.is_empty() {
            push_text(
                &mut label_group,
                label_text,
                [ctx.ox + call.x + 6.0, ctx.oy + label_y],
                SceneTextAnchor::Start,
                SceneTextBaseline::Alphabetic,
                font,
                ctx.measurer,
            )?;
        }
        emit_number_badge(
            &mut label_group,
            ctx,
            &call.number,
            ctx.ox + call.x - 3.0,
            ctx.oy + call.y + 12.0 * ctx.vertical_scale,
            false,
        )?;
        groups.push(label_group);
    }
    Ok(())
}

fn emit_creation<'a>(
    groups: &mut Vec<PositionedGroup<'a>>,
    ctx: &SceneCtx<'a>,
    index: usize,
    creation: &'a ZenumlCreationLayout,
) -> Result<()> {
    let message = &creation.message;
    let participant = &creation.participant;
    let reverse = message.to_x < message.from_x;
    let to_x = if reverse {
        participant.x + participant.width / 2.0
    } else {
        participant.x - participant.width / 2.0
    };
    let from_x = if reverse {
        message.from_x
    } else {
        message.from_x + 1.0
    };
    let label_x = from_x + (to_x - from_x) / 2.0 + if reverse { 3.5 } else { -3.0 };
    let label_y = message.y - 3.0 * ctx.vertical_scale;

    let mut edge = PositionedGroup::new(format!("creation-{index}"), SceneRole::Edge);
    if let Some(stroke) = ctx.connector_stroke(Some([6.0, 4.0])) {
        edge.line(
            [ctx.ox + from_x, ctx.oy + message.y],
            [ctx.ox + to_x, ctx.oy + message.y],
            stroke,
        );
    }
    emit_open_polyline(&mut edge, ctx, ctx.ox + to_x, ctx.oy + message.y, reverse);
    groups.push(edge);

    if !message.label.is_empty() || !message.number.is_empty() {
        let base_font = ctx.base_font(14.0, ctx.palette.message_text, ctx.native_weight);
        let font =
            apply_authored_text_style(base_font, &message.style, base_font.weight.unwrap_or(400))?;
        let mut label_group =
            PositionedGroup::new(format!("creation-{index}-label"), SceneRole::EdgeLabel);
        if !message.label.is_empty() {
            if let Some(inner) = message
                .label
                .strip_prefix('«')
                .and_then(|label| label.strip_suffix('»'))
                && inner != "create"
            {
                let measured = StyledLabelStyle {
                    base: LabelStyle {
                        family: font.css,
                        size: font.size,
                        weight: font.weight,
                        fill: font.fill,
                    },
                    style: font.style,
                }
                .measurement_style();
                let open_w = ctx
                    .measurer
                    .measure_svg_text_computed_length_px("«", &measured);
                let inner_w = ctx
                    .measurer
                    .measure_svg_text_computed_length_px(inner, &measured);
                let close_w = ctx
                    .measurer
                    .measure_svg_text_computed_length_px("»", &measured);
                if !open_w.is_finite() || !inner_w.is_finite() || !close_w.is_finite() {
                    return Err(unsupported("non-finite family text bounds"));
                }
                let start_x = ctx.ox + label_x - (open_w + inner_w + close_w + 8.0) / 2.0;
                let y = ctx.oy + label_y;
                push_text(
                    &mut label_group,
                    "«",
                    [start_x, y],
                    SceneTextAnchor::Start,
                    SceneTextBaseline::Alphabetic,
                    font,
                    ctx.measurer,
                )?;
                if !inner.is_empty() {
                    push_text(
                        &mut label_group,
                        inner,
                        [start_x + open_w + 4.0, y],
                        SceneTextAnchor::Start,
                        SceneTextBaseline::Alphabetic,
                        font,
                        ctx.measurer,
                    )?;
                }
                push_text(
                    &mut label_group,
                    "»",
                    [start_x + open_w + inner_w + 8.0, y],
                    SceneTextAnchor::Start,
                    SceneTextBaseline::Alphabetic,
                    font,
                    ctx.measurer,
                )?;
            } else {
                push_text(
                    &mut label_group,
                    &message.label,
                    [ctx.ox + label_x, ctx.oy + label_y],
                    SceneTextAnchor::Middle,
                    SceneTextBaseline::Alphabetic,
                    font,
                    ctx.measurer,
                )?;
            }
        }
        emit_number_badge(
            &mut label_group,
            ctx,
            &message.number,
            ctx.ox + from_x.min(to_x) - 4.0,
            ctx.oy + label_y,
            false,
        )?;
        groups.push(label_group);
    }
    Ok(())
}

fn emit_return<'a>(
    groups: &mut Vec<PositionedGroup<'a>>,
    ctx: &SceneCtx<'a>,
    index: usize,
    returned: &'a ZenumlReturnLayout,
    label_text: &'a str,
) -> Result<()> {
    let font = ctx.base_font(14.0, ctx.palette.message_text, ctx.native_weight);
    if returned.is_self {
        let icon_x = returned.from_x + 4.0;
        let icon_y = returned.y - 12.0 * ctx.vertical_scale;
        if let Some(icon_fill) = ctx.palette.return_icon_fill {
            let mut icon_group =
                PositionedGroup::new(format!("return-{index}-icon"), SceneRole::Edge).with_effects(
                    scale_translate_effects(
                        SELF_RETURN_ICON_SCALE,
                        ctx.ox + icon_x,
                        ctx.oy + icon_y,
                    ),
                );
            for d in SELF_RETURN_ICON_PATHS {
                let commands = bez_path_to_commands(d, ctx.work_meter)?;
                icon_group.path(
                    commands,
                    ScenePaint {
                        fill: Some(icon_fill),
                        stroke: None,
                    },
                );
            }
            groups.push(icon_group);
        }
        if !label_text.is_empty() {
            let mut label_group =
                PositionedGroup::new(format!("return-{index}-label"), SceneRole::EdgeLabel);
            push_text(
                &mut label_group,
                label_text,
                [ctx.ox + icon_x + 16.0, ctx.oy + returned.y - 1.0],
                SceneTextAnchor::Start,
                SceneTextBaseline::Alphabetic,
                font,
                ctx.measurer,
            )?;
            groups.push(label_group);
        }
        return Ok(());
    }

    let line_y = returned.y.floor();
    let label_x = returned.from_x.min(returned.to_x)
        + (returned.to_x - returned.from_x).abs() / 2.0
        + if returned.is_reverse { 3.5 } else { -3.5 };
    let label_y = line_y - 3.0;

    let mut edge = PositionedGroup::new(format!("return-{index}"), SceneRole::Edge);
    if let Some(stroke) = ctx.connector_stroke(Some([6.0, 4.0])) {
        edge.line(
            [ctx.ox + returned.from_x, ctx.oy + line_y],
            [ctx.ox + returned.to_x, ctx.oy + line_y],
            stroke,
        );
    }
    emit_open_polyline(
        &mut edge,
        ctx,
        ctx.ox + returned.to_x,
        ctx.oy + line_y,
        returned.is_reverse,
    );
    groups.push(edge);

    if !label_text.is_empty() || !returned.number.is_empty() {
        let mut label_group =
            PositionedGroup::new(format!("return-{index}-label"), SceneRole::EdgeLabel);
        if !label_text.is_empty() {
            push_text(
                &mut label_group,
                label_text,
                [ctx.ox + label_x, ctx.oy + label_y],
                SceneTextAnchor::Middle,
                SceneTextBaseline::Alphabetic,
                font,
                ctx.measurer,
            )?;
        }
        emit_number_badge(
            &mut label_group,
            ctx,
            &returned.number,
            ctx.ox + returned.from_x.min(returned.to_x) - 4.0,
            ctx.oy + label_y,
            false,
        )?;
        groups.push(label_group);
    }
    Ok(())
}

fn emit_message_arrowhead(
    group: &mut PositionedGroup<'_>,
    ctx: &SceneCtx<'_>,
    tip_x: f64,
    tip_y: f64,
    points_left: bool,
    allow_filled: bool,
) {
    // Matches `svg.rs` `<svg width="7" height="10" viewBox="0 0 7 9">` centered via
    // `xMidYMid meet`: uniform scale 1.0 and vertical inset (10 - 9) / 2 = 0.5.
    let origin_x = if points_left { tip_x } else { tip_x - 7.0 };
    let origin_y = tip_y - 4.5;
    emit_local_arrow_glyph(group, ctx, origin_x, origin_y, points_left, allow_filled);
}

fn emit_local_arrow_glyph(
    group: &mut PositionedGroup<'_>,
    ctx: &SceneCtx<'_>,
    origin_x: f64,
    origin_y: f64,
    points_left: bool,
    allow_filled: bool,
) {
    let Some(stroke) = ctx.round_connector_stroke() else {
        return;
    };
    let map_point = |[px, py]: [f64; 2]| {
        let local_x = if points_left { 7.0 - px } else { px };
        [origin_x + local_x, origin_y + py]
    };
    let filled = allow_filled
        .then(|| filled_arrow_points(ctx.native))
        .flatten();
    if let Some(points) = filled {
        group.polygon(
            points.iter().copied().map(map_point).collect(),
            ScenePaint {
                fill: ctx.palette.connector_color,
                stroke: Some(stroke),
            },
        );
    } else {
        let [p0, p1, p2] = OPEN_ARROW_POINTS.map(map_point);
        group.path(
            vec![
                ScenePathCommand::MoveTo(p0),
                ScenePathCommand::LineTo(p1),
                ScenePathCommand::LineTo(p2),
            ],
            ScenePaint {
                fill: None,
                stroke: Some(stroke),
            },
        );
    }
}

fn filled_arrow_points(native: Option<&ZenumlNativeStyle>) -> Option<&'static [[f64; 2]]> {
    match native.map(|style| style.form.marker_style) {
        None | Some(MarkerStyle::Classic) => Some(&CLASSIC_ARROW_POINTS),
        Some(MarkerStyle::Filled) => Some(&FILLED_ARROW_POINTS),
        Some(MarkerStyle::Stealth) => Some(&STEALTH_ARROW_POINTS),
        Some(MarkerStyle::Open) => None,
    }
}

fn emit_open_polyline(
    group: &mut PositionedGroup<'_>,
    ctx: &SceneCtx<'_>,
    tip_x: f64,
    tip_y: f64,
    points_left: bool,
) {
    let Some(stroke) = ctx.round_connector_stroke() else {
        return;
    };
    let direction = if points_left { 1.0 } else { -1.0 };
    let base_x = tip_x + direction * 5.15;
    group.path(
        vec![
            ScenePathCommand::MoveTo([base_x, tip_y - 3.25]),
            ScenePathCommand::LineTo([tip_x, tip_y]),
            ScenePathCommand::LineTo([base_x, tip_y + 3.25]),
        ],
        ScenePaint {
            fill: None,
            stroke: Some(stroke),
        },
    );
}

fn emit_number_badge<'a>(
    group: &mut PositionedGroup<'a>,
    ctx: &SceneCtx<'a>,
    number: &'a str,
    x: f64,
    y: f64,
    centered: bool,
) -> Result<()> {
    if number.is_empty() {
        return Ok(());
    }
    let weight = if ctx.native.is_some() {
        ctx.native_weight
    } else {
        Some(100)
    };
    let font = ctx.base_font(12.0, ctx.palette.seq_number_text, weight);
    if let Some(&width) = ctx
        .native
        .and_then(|native| native.number_widths.get(number))
    {
        let height = font.size * 1.4;
        let cy = if centered { y } else { y - font.size * 0.35 };
        let pill = rect(x - width, cy - height / 2.0, width, height)?;
        if let Some(badge_fill) = ctx.palette.seq_badge_fill {
            group.push(SceneItem::Rect(SceneRect {
                bounds: scene_box(pill),
                radius: height / 2.0,
                paint: ScenePaint {
                    fill: Some(badge_fill),
                    stroke: None,
                },
            }));
        }
        push_text(
            group,
            number,
            [x - width / 2.0, cy],
            SceneTextAnchor::Middle,
            SceneTextBaseline::Central,
            font,
            ctx.measurer,
        )
    } else {
        let baseline = if centered {
            SceneTextBaseline::Central
        } else {
            SceneTextBaseline::Alphabetic
        };
        push_text(
            group,
            number,
            [x, y],
            SceneTextAnchor::End,
            baseline,
            font,
            ctx.measurer,
        )
    }
}

fn emit_fragment<'a>(
    groups: &mut Vec<PositionedGroup<'a>>,
    ctx: &SceneCtx<'a>,
    index: usize,
    fragment: &'a ZenumlFragmentLayout,
    condition_text: Option<&'a str>,
    section_inners: &mut std::slice::Iter<'a, String>,
) -> Result<()> {
    let kind_label = match fragment.kind {
        ZenumlLayoutFragmentKind::Loop => "Loop",
        ZenumlLayoutFragmentKind::Alternative => "Alt",
        ZenumlLayoutFragmentKind::Parallel => "Par",
        ZenumlLayoutFragmentKind::Optional => "Opt",
        ZenumlLayoutFragmentKind::Critical => "Critical",
        ZenumlLayoutFragmentKind::Section => "Section",
        ZenumlLayoutFragmentKind::TryCatchFinally => "Try",
        ZenumlLayoutFragmentKind::Reference => "Ref",
    };
    let header_x = fragment.x + 1.0;
    let header_y = fragment.header_y;
    let border_rect = rect(
        ctx.ox + fragment.x + 0.5,
        ctx.oy + fragment.y + 0.5,
        fragment.width - 1.0,
        fragment.height - 1.0,
    )?;
    let header_rect = rect(
        ctx.ox + header_x,
        ctx.oy + header_y,
        fragment.width - 2.0,
        25.0 * ctx.vertical_scale,
    )?;

    let mut frame_group = PositionedGroup::new(format!("fragment-{index}"), SceneRole::Cluster);
    if ctx.palette.fragment_border_stroke.is_some() {
        frame_group.push(SceneItem::Rect(SceneRect {
            bounds: scene_box(border_rect),
            radius: ctx.palette.fragment_radius,
            paint: ScenePaint {
                fill: None,
                stroke: ctx.palette.fragment_border_stroke,
            },
        }));
    }
    if let Some(header_fill) = ctx.palette.fragment_header_fill {
        frame_group.push(SceneItem::Rect(SceneRect {
            bounds: scene_box(header_rect),
            radius: 0.0,
            paint: ScenePaint {
                fill: Some(header_fill),
                stroke: None,
            },
        }));
    }
    groups.push(frame_group);

    emit_fragment_icon(
        groups,
        ctx,
        format!("fragment-{index}-icon"),
        fragment.kind,
        header_x + 4.0 * ctx.vertical_scale,
        header_y,
    )?;

    let label_weight = if ctx.native.is_some() {
        ctx.native_weight
    } else {
        Some(600)
    };
    let mut header_group =
        PositionedGroup::new(format!("fragment-{index}-header"), SceneRole::Cluster);
    push_text(
        &mut header_group,
        kind_label,
        [
            ctx.ox + header_x + 26.0 * ctx.vertical_scale,
            ctx.oy + header_y + 12.0 * ctx.vertical_scale,
        ],
        SceneTextAnchor::Start,
        SceneTextBaseline::Central,
        ctx.base_font(14.0, ctx.palette.fragment_label_text, label_weight),
        ctx.measurer,
    )?;
    emit_number_badge(
        &mut header_group,
        ctx,
        &fragment.number,
        ctx.ox + fragment.x - 3.0,
        ctx.oy + header_y + 8.0 * ctx.vertical_scale,
        true,
    )?;
    if let Some(condition_text) = condition_text {
        emit_bracketed_label(
            &mut header_group,
            ctx,
            ctx.ox + header_x,
            ctx.oy + header_y + 40.0 * ctx.vertical_scale,
            condition_text,
            fragment.label_width,
        )?;
    }
    groups.push(header_group);

    for (section_offset, section) in fragment.sections.iter().skip(1).enumerate() {
        ctx.work_meter.charge_emit_work(1)?;
        let section_index = section_offset + 1;
        if let Some(stroke) = ctx.palette.fragment_separator_stroke {
            let separator_y = ctx.oy + section.y + 0.5;
            let mut sep_group = PositionedGroup::new(
                format!("fragment-{index}-sep-{section_index}"),
                SceneRole::Cluster,
            );
            sep_group.line(
                [
                    ctx.ox + fragment.x + 1.0 + section.content_inset_left.unwrap_or_default(),
                    separator_y,
                ],
                [ctx.ox + fragment.x + fragment.width - 1.0, separator_y],
                stroke,
            );
            groups.push(sep_group);
        }

        if section.inner_label.is_some() {
            let inner = section_inners
                .next()
                .expect("one retained label per fragment section inner_label");
            let mut sec_group = PositionedGroup::new(
                format!("fragment-{index}-section-{section_index}"),
                SceneRole::Cluster,
            );
            emit_bracketed_label(
                &mut sec_group,
                ctx,
                ctx.ox + fragment.x + 1.0,
                ctx.oy + section.y + 16.0 * ctx.vertical_scale,
                inner,
                section.inner_label_width,
            )?;
            groups.push(sec_group);
        } else if let (Some(keyword), Some(detail)) = (&section.keyword, &section.detail) {
            let keyword_width = section.keyword_width.unwrap_or(0.0);
            let bg_width = keyword_width + section.detail_width.unwrap_or(0.0) + 16.0;
            let bg_rect = rect(
                ctx.ox + fragment.x + 1.0,
                ctx.oy + section.y + 1.0,
                bg_width,
                20.0 * ctx.vertical_scale,
            )?;
            let mut sec_group = PositionedGroup::new(
                format!("fragment-{index}-section-{section_index}"),
                SceneRole::Cluster,
            )
            .with_effects(SceneGroupEffects {
                opacity: Some(0.65),
                ..Default::default()
            });
            if let Some(bg_fill) = ctx.palette.section_bg_fill {
                sec_group.push(SceneItem::Rect(SceneRect {
                    bounds: scene_box(bg_rect),
                    radius: 0.0,
                    paint: ScenePaint {
                        fill: Some(bg_fill),
                        stroke: None,
                    },
                }));
            }
            let kw_font = ctx.base_font(14.0, ctx.palette.section_kw_text, ctx.native_weight);
            let baseline_y = ctx.oy + section.y + 16.0 * ctx.vertical_scale;
            push_text(
                &mut sec_group,
                keyword,
                [ctx.ox + fragment.x + 5.0, baseline_y],
                SceneTextAnchor::Start,
                SceneTextBaseline::Alphabetic,
                kw_font,
                ctx.measurer,
            )?;
            push_text(
                &mut sec_group,
                detail,
                [ctx.ox + fragment.x + 13.0 + keyword_width, baseline_y],
                SceneTextAnchor::Start,
                SceneTextBaseline::Alphabetic,
                kw_font,
                ctx.measurer,
            )?;
            groups.push(sec_group);
        } else if !section.label.is_empty() {
            let bg_rect = rect(
                ctx.ox + fragment.x + 1.0,
                ctx.oy + section.y + 1.0,
                section.label_width.unwrap_or(0.0) + 8.0,
                20.0 * ctx.vertical_scale,
            )?;
            let mut sec_group = PositionedGroup::new(
                format!("fragment-{index}-section-{section_index}"),
                SceneRole::Cluster,
            )
            .with_effects(SceneGroupEffects {
                opacity: Some(0.65),
                ..Default::default()
            });
            if let Some(bg_fill) = ctx.palette.section_bg_fill {
                sec_group.push(SceneItem::Rect(SceneRect {
                    bounds: scene_box(bg_rect),
                    radius: 0.0,
                    paint: ScenePaint {
                        fill: Some(bg_fill),
                        stroke: None,
                    },
                }));
            }
            let sec_font = ctx.base_font(14.0, ctx.palette.fragment_text, ctx.native_weight);
            push_text(
                &mut sec_group,
                &section.label,
                [
                    ctx.ox + fragment.x + 5.0,
                    ctx.oy + section.y + 16.0 * ctx.vertical_scale,
                ],
                SceneTextAnchor::Start,
                SceneTextBaseline::Alphabetic,
                sec_font,
                ctx.measurer,
            )?;
            groups.push(sec_group);
        }
    }
    Ok(())
}

fn emit_bracketed_label<'a>(
    group: &mut PositionedGroup<'a>,
    ctx: &SceneCtx<'a>,
    x: f64,
    y: f64,
    inner: &'a str,
    inner_width: Option<f64>,
) -> Result<()> {
    let bracket_font = ctx.base_font(14.0, ctx.palette.fragment_text, ctx.native_weight);
    let inner_font = FontSpec {
        fill: opacity_color(ctx.palette.fragment_text, 0.65)?,
        ..bracket_font
    };
    let inner_x = x + 7.89;
    let close_x = inner_x + inner_width.unwrap_or(0.0) + 4.0;
    push_text(
        group,
        "[",
        [x, y],
        SceneTextAnchor::Start,
        SceneTextBaseline::Alphabetic,
        bracket_font,
        ctx.measurer,
    )?;
    if !inner.is_empty() {
        push_text(
            group,
            inner,
            [inner_x, y],
            SceneTextAnchor::Start,
            SceneTextBaseline::Alphabetic,
            inner_font,
            ctx.measurer,
        )?;
    }
    push_text(
        group,
        "]",
        [close_x, y],
        SceneTextAnchor::Start,
        SceneTextBaseline::Alphabetic,
        bracket_font,
        ctx.measurer,
    )
}

fn emit_fragment_icon<'a>(
    groups: &mut Vec<PositionedGroup<'a>>,
    ctx: &SceneCtx<'a>,
    id: String,
    kind: ZenumlLayoutFragmentKind,
    x: f64,
    y: f64,
) -> Result<()> {
    // Matches `svg.rs` `<svg width="20*s" height="24*s" viewBox="0 0 W W">` centered via
    // `xMidYMid meet`: uniform scale `20*s / W` and vertical inset `(24*s - 20*s) / 2 = 2*s`.
    let view_box_size = match kind {
        ZenumlLayoutFragmentKind::Loop => 1024.0,
        ZenumlLayoutFragmentKind::TryCatchFinally => 76.0,
        ZenumlLayoutFragmentKind::Section => 15.0,
        ZenumlLayoutFragmentKind::Alternative
        | ZenumlLayoutFragmentKind::Optional
        | ZenumlLayoutFragmentKind::Parallel
        | ZenumlLayoutFragmentKind::Critical
        | ZenumlLayoutFragmentKind::Reference => 24.0,
    };
    let scale = 20.0 * ctx.vertical_scale / view_box_size;
    let tx = ctx.ox + x;
    let ty = ctx.oy + y + 2.0 * ctx.vertical_scale;

    let mut group = PositionedGroup::new(id, SceneRole::Cluster)
        .with_effects(scale_translate_effects(scale, tx, ty));
    match kind {
        ZenumlLayoutFragmentKind::Alternative
        | ZenumlLayoutFragmentKind::Critical
        | ZenumlLayoutFragmentKind::Parallel
        | ZenumlLayoutFragmentKind::Reference => {
            let Some(color) = ctx.palette.fragment_icon_stroked else {
                return Ok(());
            };
            let stroke = SceneStroke {
                color,
                width: 1.5,
                dash: None,
                line_cap: SceneLineCap::Round,
                line_join: SceneLineJoin::Round,
            };
            let paths = match kind {
                ZenumlLayoutFragmentKind::Alternative => FRAGMENT_ALT_PATHS,
                ZenumlLayoutFragmentKind::Critical => FRAGMENT_CRITICAL_PATHS,
                ZenumlLayoutFragmentKind::Parallel => FRAGMENT_PAR_PATHS,
                ZenumlLayoutFragmentKind::Reference => FRAGMENT_REF_PATHS,
                _ => return Ok(()),
            };
            for &d in paths {
                let commands = bez_path_to_commands(d, ctx.work_meter)?;
                group.path(
                    commands,
                    ScenePaint {
                        fill: None,
                        stroke: Some(stroke),
                    },
                );
            }
        }
        ZenumlLayoutFragmentKind::Optional => {
            let Some(color) = ctx.palette.fragment_icon_stroked else {
                return Ok(());
            };
            group.push(SceneItem::Circle(SceneCircle {
                center: [12.0, 12.0],
                radius: 7.0,
                paint: ScenePaint {
                    fill: None,
                    stroke: Some(SceneStroke {
                        color,
                        width: 1.5,
                        dash: Some([3.0, 2.0]),
                        line_cap: SceneLineCap::Round,
                        line_join: SceneLineJoin::Miter,
                    }),
                },
            }));
        }
        ZenumlLayoutFragmentKind::Loop | ZenumlLayoutFragmentKind::TryCatchFinally => {
            let (svg, color) = match kind {
                ZenumlLayoutFragmentKind::Loop => (
                    include_str!("../../assets/zenuml/fragment-loop.svg"),
                    ctx.palette.fragment_icon_filled,
                ),
                ZenumlLayoutFragmentKind::TryCatchFinally => (
                    include_str!("../../assets/zenuml/fragment-tcf.svg"),
                    ctx.palette.fragment_icon_stroked,
                ),
                _ => return Ok(()),
            };
            let Some(color) = color else {
                return Ok(());
            };
            let paths = extract_svg_path_ds(svg)?;
            let Some(&d) = paths.first() else {
                return Err(unsupported("zenuml icon path"));
            };
            let commands = bez_path_to_commands(d, ctx.work_meter)?;
            group.path(
                commands,
                ScenePaint {
                    fill: Some(color),
                    stroke: None,
                },
            );
        }
        ZenumlLayoutFragmentKind::Section => {
            let Some(color) = ctx.palette.fragment_icon_stroked else {
                return Ok(());
            };
            // `fragment-section.svg` is 14 r=0.5 dots plus a 1px hollow frame spanning
            // `[1,14]x[4,11]` (rx=1 outer, `[2,13]x[5,10]` sharp inner).
            let dot_paint = ScenePaint {
                fill: Some(color),
                stroke: None,
            };
            for cy in [1.5, 13.5] {
                for cx in FRAGMENT_SECTION_DOT_XS {
                    group.push(SceneItem::Circle(SceneCircle {
                        center: [cx, cy],
                        radius: 0.5,
                        paint: dot_paint,
                    }));
                }
            }
            group.push(SceneItem::Rect(SceneRect {
                bounds: SceneBox {
                    x: 1.5,
                    y: 4.5,
                    width: 12.0,
                    height: 6.0,
                },
                radius: 0.5,
                paint: ScenePaint {
                    fill: None,
                    stroke: Some(SceneStroke::new(color, 1.0)),
                },
            }));
        }
    }
    groups.push(group);
    Ok(())
}

fn emit_divider<'a>(
    groups: &mut Vec<PositionedGroup<'a>>,
    ctx: &SceneCtx<'a>,
    index: usize,
    divider: &ZenumlDividerLayout,
    label_text: &'a str,
) -> Result<()> {
    let center_x = divider.width / 2.0;
    let rect_width = divider.label_width + 17.0;
    let rect_height = 27.0 * ctx.vertical_scale;
    let rect_x = center_x - rect_width / 2.0;
    let rect_y = divider.y - rect_height / 2.0;
    let outer_left = rect_x - 0.5;
    let outer_right = rect_x + rect_width + 0.5;
    let bg_rect = rect(ctx.ox + rect_x, ctx.oy + rect_y, rect_width, rect_height)?;

    let mut group = PositionedGroup::new(format!("divider-{index}"), SceneRole::Annotation);
    if let Some(stroke) = ctx.palette.divider_line_stroke {
        let y = ctx.oy + divider.y;
        group.line([ctx.ox, y], [ctx.ox + outer_left, y], stroke);
        group.line(
            [ctx.ox + outer_right, y],
            [ctx.ox + divider.width, y],
            stroke,
        );
    }
    group.push(SceneItem::Rect(SceneRect {
        bounds: scene_box(bg_rect),
        radius: 2.0,
        paint: ScenePaint {
            fill: ctx.palette.divider_bg_fill,
            stroke: ctx.palette.divider_bg_stroke,
        },
    }));
    if !label_text.is_empty() {
        push_text(
            &mut group,
            label_text,
            [ctx.ox + center_x, ctx.oy + divider.y],
            SceneTextAnchor::Middle,
            SceneTextBaseline::Central,
            ctx.base_font(14.0, ctx.palette.divider_text, ctx.native_weight),
            ctx.measurer,
        )?;
    }
    groups.push(group);
    Ok(())
}

fn push_text<'a>(
    group: &mut PositionedGroup<'a>,
    text: &'a str,
    position: [f64; 2],
    anchor: SceneTextAnchor,
    baseline: SceneTextBaseline,
    font: FontSpec<'a>,
    measurer: &dyn TextMeasurer,
) -> Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    let measure_baseline = match baseline {
        SceneTextBaseline::Alphabetic => LabelBaseline::Alphabetic,
        SceneTextBaseline::Central | SceneTextBaseline::Middle => LabelBaseline::Middle,
    };
    let styled = StyledLabelStyle {
        base: LabelStyle {
            family: font.css,
            size: font.size,
            weight: font.weight,
            fill: font.fill,
        },
        style: font.style,
    };
    if let Some(positioned) = label_styled(
        text,
        Point::new(position[0], position[1]),
        anchor,
        measure_baseline,
        styled,
        measurer,
    )? {
        group.push(SceneItem::Text(SceneText {
            text,
            position,
            dy: 0.0,
            anchor,
            baseline,
            style: SceneTextStyle {
                families: font.families,
                size: font.size,
                weight: font.weight,
                style: font.style,
                fill: font.fill,
            },
            reserved_bounds: Some(scene_box(positioned.bounds())),
        }));
    }
    Ok(())
}

fn apply_authored_text_style<'a>(
    mut font: FontSpec<'a>,
    authored: &BTreeMap<String, String>,
    inherited_weight: u16,
) -> Result<FontSpec<'a>> {
    for (key, value) in authored {
        match key.as_str() {
            "fill" => font.fill = ink(value)?,
            "font-weight" => {
                font.weight = Some(
                    resolve_css_font_weight(value, inherited_weight)
                        .ok_or_else(|| unsupported("zenuml authored font weight"))?,
                );
            }
            "font-style" => {
                let trimmed = value.trim();
                font.style = if trimmed.eq_ignore_ascii_case("normal") {
                    FontStyle::Normal
                } else if trimmed.eq_ignore_ascii_case("italic") {
                    FontStyle::Italic
                } else if trimmed.eq_ignore_ascii_case("oblique") {
                    FontStyle::Oblique
                } else {
                    return Err(unsupported("zenuml authored font style"));
                };
            }
            "text-decoration" => return Err(unsupported("zenuml text decoration")),
            _ => return Err(unsupported("zenuml authored text style")),
        }
    }
    Ok(font)
}

fn validate_native_form(native: &ZenumlNativeStyle) -> Result<()> {
    let values = [
        native.form.stroke_width,
        native.form.connector_width,
        native.form.radius,
        native.form.container_radius,
    ];
    if values
        .into_iter()
        .all(|value| value.is_finite() && value >= 0.0)
    {
        Ok(())
    } else {
        Err(unsupported("zenuml form geometry"))
    }
}

fn parse_validated_font_stack(css: &str) -> Result<ParsedCssFontStack> {
    parse_css_font_stack(css).ok_or_else(|| unsupported("zenuml font stack"))
}

fn collect_families(stack: &ParsedCssFontStack) -> Result<Vec<SceneFontFamily<'_>>> {
    let families = stack
        .resolved_families()
        .map(|(name, generic)| {
            generic.map_or(SceneFontFamily::Named(name), SceneFontFamily::Generic)
        })
        .collect::<Vec<_>>();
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
        return Err(unsupported("zenuml font stack"));
    }
    Ok(families)
}

fn theme_color(color: Color) -> SceneColor {
    let [red, green, blue, alpha] = color.channels().map(f64::from);
    SceneColor {
        red,
        green,
        blue,
        alpha: alpha / 255.0,
    }
}

fn stroke_opt(value: &str, width: f64) -> Result<Option<SceneStroke>> {
    if !width.is_finite() || width < 0.0 {
        return Err(unsupported("invalid family stroke width"));
    }
    Ok(fill(value)?.map(|color| SceneStroke::new(color, width)))
}

fn dashed_stroke_opt(value: &str, width: f64, dash: [f64; 2]) -> Result<Option<SceneStroke>> {
    Ok(stroke_opt(value, width)?.map(|stroke| SceneStroke {
        dash: Some(dash),
        ..stroke
    }))
}

fn scale_translate_effects(scale: f64, tx: f64, ty: f64) -> SceneGroupEffects {
    SceneGroupEffects {
        transform: Some(SceneGroupTransform {
            columns: [[scale, 0.0], [0.0, scale]],
            translation: [tx, ty],
        }),
        ..Default::default()
    }
}

fn extract_svg_path_ds(svg: &str) -> Result<Vec<&str>> {
    let mut paths = Vec::new();
    let mut rest = svg;
    while let Some(pos) = rest.find("d=\"") {
        let preceded_by_ws = pos > 0 && rest.as_bytes()[pos - 1].is_ascii_whitespace();
        let after = &rest[pos + 3..];
        let Some(end) = after.find('"') else {
            return Err(unsupported("zenuml icon path"));
        };
        if preceded_by_ws {
            paths.push(&after[..end]);
        }
        rest = &after[end + 1..];
    }
    Ok(paths)
}

fn bez_path_to_commands(d: &str, work_meter: &OperationWorkMeter) -> Result<Vec<ScenePathCommand>> {
    let path = BezPath::from_svg(d).map_err(|_| unsupported("zenuml icon path"))?;
    let elements = path.elements();
    work_meter.charge_emit_work(1 + elements.len())?;
    let mut commands = Vec::with_capacity(elements.len());
    for element in elements {
        match *element {
            PathEl::MoveTo(p) => commands.push(ScenePathCommand::MoveTo([p.x, p.y])),
            PathEl::LineTo(p) => commands.push(ScenePathCommand::LineTo([p.x, p.y])),
            PathEl::QuadTo(c, e) => commands.push(ScenePathCommand::QuadTo {
                control: [c.x, c.y],
                end: [e.x, e.y],
            }),
            PathEl::CurveTo(c1, c2, e) => commands.push(ScenePathCommand::CubicTo {
                control1: [c1.x, c1.y],
                control2: [c2.x, c2.y],
                end: [e.x, e.y],
            }),
            PathEl::ClosePath => commands.push(ScenePathCommand::Close),
        }
    }
    if !matches!(commands.first(), Some(ScenePathCommand::MoveTo(_))) {
        return Err(unsupported("zenuml icon path"));
    }
    Ok(commands)
}

fn decode_plain_comment_lines(
    text: &str,
    work_meter: &OperationWorkMeter,
) -> Result<Vec<(usize, String)>> {
    work_meter.charge_emit_work(1 + text.len())?;
    if text.len() > MAX_MARKDOWN_COMMENT_BYTES {
        return Err(Error::InvalidModel {
            message: format!("ZenUML Markdown comment exceeds {MAX_MARKDOWN_COMMENT_BYTES} bytes"),
        });
    }

    let mut lines: Vec<(usize, String)> = Vec::new();
    let mut line_open = false;
    let mut line_index = 0usize;
    let mut pending_breaks = 0usize;
    let mut events = Parser::new_ext(text, Options::ENABLE_STRIKETHROUGH);
    work_meter.charge_emit_work(1)?;
    loop {
        work_meter.charge_emit_work(1)?;
        let Some(event) = events.next() else {
            break;
        };
        match event {
            Event::Start(Tag::Strong | Tag::Emphasis | Tag::CodeBlock(_))
            | Event::End(TagEnd::Strong | TagEnd::Emphasis | TagEnd::CodeBlock) => {
                return Err(unsupported("zenuml styled markdown comment"));
            }
            Event::Html(_) | Event::InlineHtml(_) => {
                return Err(unsupported("zenuml HTML comment"));
            }
            Event::Text(chunk) | Event::Code(chunk) => {
                for (index, segment) in chunk.split('\n').enumerate() {
                    work_meter.charge_emit_work(1)?;
                    if index > 0 {
                        pending_breaks += 1;
                    }
                    append_decoded_comment_segment(
                        segment,
                        &mut lines,
                        &mut line_open,
                        &mut line_index,
                        &mut pending_breaks,
                        work_meter,
                    )?;
                }
            }
            Event::SoftBreak | Event::HardBreak => pending_breaks += 1,
            Event::End(TagEnd::Paragraph) if line_open && pending_breaks == 0 => {
                pending_breaks = 1;
            }
            _ => {}
        }
    }
    Ok(lines)
}

fn append_decoded_comment_segment(
    text: &str,
    lines: &mut Vec<(usize, String)>,
    line_open: &mut bool,
    line_index: &mut usize,
    pending_breaks: &mut usize,
    work_meter: &OperationWorkMeter,
) -> Result<()> {
    let mut started = false;
    let mut rest = text;
    let mut decode_ampersands = None;
    let mut scanned = 0usize;
    while let Some(ch) = rest.chars().next() {
        if scanned == 0 || scanned >= 256 {
            work_meter.charge_emit_work(1)?;
            scanned = 0;
        }
        let mut decoded = Cow::Borrowed(&rest[..ch.len_utf8()]);
        let mut consumed = ch.len_utf8();
        match ch {
            '&' if rest.starts_with("&#") => {
                (consumed, decoded) = comment_numeric_entity(rest, 2, work_meter)?;
            }
            '&' if rest
                .as_bytes()
                .get(1)
                .is_some_and(u8::is_ascii_alphanumeric) =>
            {
                if decode_ampersands.is_none() {
                    let candidate = comment_ampersand_entity(rest, 1, work_meter)?;
                    if candidate.1 == rest[..candidate.0] {
                        (consumed, decoded) = candidate;
                    } else {
                        let decode = comment_has_mermaid_entities(text, work_meter)?;
                        decode_ampersands = Some(decode);
                        if decode {
                            (consumed, decoded) = candidate;
                        }
                    }
                } else if decode_ampersands == Some(true) {
                    (consumed, decoded) = comment_ampersand_entity(rest, 1, work_meter)?;
                }
            }
            '#' => {
                let body = &rest[1..];
                let len = comment_entity_name_len(body, 63, |byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'+')
                });
                if let Some(end) = comment_entity_terminator(&body[len..]) {
                    consumed = 1 + len + end;
                    decoded = decode_mermaid_entities_to_unicode(&rest[..consumed]);
                }
            }
            'ﬂ' if rest.starts_with("ﬂ°°") => {
                (consumed, decoded) = comment_numeric_entity(rest, "ﬂ°°".len(), work_meter)?;
            }
            'ﬂ' if rest.starts_with("ﬂ°") => {
                (consumed, decoded) = comment_ampersand_entity(rest, "ﬂ°".len(), work_meter)?;
            }
            '¶' if rest.starts_with("¶ß") => {
                decoded = Cow::Borrowed(";");
                consumed = "¶ß".len();
            }
            _ => {}
        }
        for scalar in decoded.chars().filter(|&scalar| is_xml_1_0_char(scalar)) {
            if !started {
                if !*line_open {
                    *line_index = std::mem::take(pending_breaks);
                    *line_open = true;
                    lines.push((*line_index, String::new()));
                } else if *pending_breaks > 0 {
                    *line_index += std::mem::take(pending_breaks);
                    lines.push((*line_index, String::new()));
                }
                started = true;
            }
            lines.last_mut().expect("comment line open").1.push(scalar);
        }
        rest = &rest[consumed..];
        scanned += consumed;
    }
    Ok(())
}

fn comment_has_mermaid_entities(mut text: &str, work_meter: &OperationWorkMeter) -> Result<bool> {
    while !text.is_empty() {
        work_meter.charge_emit_work(1)?;
        let end = text.floor_char_boundary(256.min(text.len()));
        if text[..end].contains(['#', 'ﬂ', '¶']) {
            return Ok(true);
        }
        text = &text[end..];
    }
    Ok(false)
}

fn comment_ampersand_entity<'a>(
    source: &'a str,
    prefix: usize,
    work_meter: &OperationWorkMeter,
) -> Result<(usize, Cow<'a, str>)> {
    let body = &source[prefix..];
    if body.starts_with('#') {
        return comment_numeric_entity(source, prefix + 1, work_meter);
    }
    let name = comment_entity_name_len(body, 64, |byte| byte.is_ascii_alphanumeric());
    let end = prefix + name + comment_entity_terminator(&body[name..]).unwrap_or(0);
    let entity = &source[..end];
    let decoded = if prefix == 1 && !entity.ends_with("¶ß") {
        decode_html_entities_to_unicode(entity)
    } else {
        decode_mermaid_entities_to_unicode(entity)
    };
    Ok((end, decoded))
}

fn comment_numeric_entity<'a>(
    source: &'a str,
    prefix: usize,
    work_meter: &OperationWorkMeter,
) -> Result<(usize, Cow<'a, str>)> {
    let (digits_start, radix) = if source[prefix..].starts_with(['x', 'X']) {
        (prefix + 1, 16)
    } else {
        (prefix, 10)
    };
    let mut number = 0u32;
    let mut end = digits_start;
    for byte in source[digits_start..].bytes() {
        let Some(digit) = char::from(byte).to_digit(radix) else {
            break;
        };
        if (end - digits_start).is_multiple_of(256) {
            work_meter.charge_emit_work(1)?;
        }
        number = number.saturating_mul(radix).saturating_add(digit);
        end += 1;
    }
    if end == digits_start {
        return Ok((
            prefix,
            decode_mermaid_entities_to_unicode(&source[..prefix]),
        ));
    }
    end += comment_entity_terminator(&source[end..]).unwrap_or(0);
    let reference = format!("&#{number};");
    Ok((
        end,
        Cow::Owned(decode_html_entities_to_unicode(&reference).into_owned()),
    ))
}
