use merman_model::{OperationPhase, families::cynefin::CynefinDiagramModel};
use merman_render_core::{
    Result,
    number_format::canonicalize_number,
    paint_scene::{positioned::*, *},
    resources::OperationWorkMeter,
    root_svg::RootViewportContext,
    text::{FontStyle, TextMeasurer},
};

use super::{
    CONFUSION_OPACITY, CONFUSION_RADIUS_FRACTION, CynefinDiagramLayout, CynefinStyle,
    CynefinTextRole, DOMAIN_CONFUSION, DOMAIN_OPACITY, ITEM_OPACITY, OVERFLOW_OPACITY, domain_fill,
    domain_model_and_practice, domain_title, quadrant_domains, resolve_seed, seeded_random,
};

const ARROW_MARKER_COMMANDS: [ScenePathCommand; 4] = [
    ScenePathCommand::MoveTo([0.0, 0.0]),
    ScenePathCommand::LineTo([10.0, 5.0]),
    ScenePathCommand::LineTo([0.0, 10.0]),
    ScenePathCommand::Close,
];

/// Projects the prepared Cynefin matrix, organic dividers, items, and transitions into native paint.
#[allow(clippy::too_many_arguments)]
pub fn with_cynefin_compact_scene<T>(
    layout: &CynefinDiagramLayout,
    model: &CynefinDiagramModel,
    style: &CynefinStyle,
    diagram_title: Option<&str>,
    measurer: &dyn TextMeasurer,
    root_viewport: &RootViewportContext<'_>,
    canvas: Option<SceneColor>,
    work_meter: &OperationWorkMeter,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    work_meter.checkpoint(OperationPhase::Emit)?;

    let bounds = rect(0.0, 0.0, layout.total_width, layout.total_height)?;
    if canonicalize_number(bounds.width()) <= 0.0 || canonicalize_number(bounds.height()) <= 0.0 {
        return Err(unsupported("cynefin viewport has zero size"));
    }
    if !layout.width.is_finite()
        || !layout.height.is_finite()
        || layout.width < 0.0
        || layout.height < 0.0
        || !layout.padding.is_finite()
        || !layout.boundary_amplitude.is_finite()
    {
        return Err(unsupported("non-finite cynefin geometry"));
    }
    let scene_viewport = viewport(bounds, root_viewport, canvas)?;

    let theme = style.colors();
    let native = theme.native.as_deref();
    if !is_valid_stroke_width(theme.boundary_width)
        || !is_valid_stroke_width(theme.cliff_width)
        || (!layout.transitions.is_empty() && !is_valid_stroke_width(theme.arrow_width))
    {
        return Err(unsupported("invalid cynefin stroke width"));
    }
    if let Some(native) = native
        && (!(1..=1000).contains(&native.title_weight)
            || !(1..=1000).contains(&native.label_weight))
    {
        return Err(unsupported("unresolved cynefin font weight"));
    }

    let role_size = |role| {
        theme
            .font_binding
            .used_px(role)
            .ok_or_else(|| unsupported("unresolved cynefin font size"))
    };
    let domain_font_size = role_size(CynefinTextRole::DomainLabel)?;
    let subtitle_font_size = role_size(CynefinTextRole::Subtitle)?;
    let item_font_size = role_size(CynefinTextRole::Item)?;
    let transition_font_size = role_size(CynefinTextRole::TransitionLabel)?;
    let title_font_size = role_size(CynefinTextRole::Title)?;

    let body_family = style.font_family_css();
    let title_family = native
        .and_then(|native| native.title_family.as_deref())
        .unwrap_or(body_family);
    let title_weight = Some(native.map_or(700, |native| native.title_weight));
    let label_weight = native.map(|native| native.label_weight);

    let boundary_color = fill(&theme.boundary_color)?;
    let boundary_stroke = boundary_color.map(|color| SceneStroke {
        dash: Some([6.0, 3.0]),
        ..SceneStroke::new(color, theme.boundary_width)
    });
    let cliff_stroke =
        fill(&theme.cliff_color)?.map(|color| SceneStroke::new(color, theme.cliff_width));
    let confusion_fill = fill(&theme.confusion_bg)?
        .map(|color| opacity_color(color, CONFUSION_OPACITY))
        .transpose()?;
    let confusion_stroke = boundary_color.map(|color| SceneStroke {
        dash: Some([4.0, 2.0]),
        ..SceneStroke::new(color, 1.5)
    });

    let pad = layout.padding;
    let mut groups = Vec::new();

    for domain_name in quadrant_domains() {
        work_meter.charge_emit_work(1)?;
        let Some(domain) = layout
            .domain_layouts
            .iter()
            .find(|item| item.name == *domain_name)
        else {
            continue;
        };
        let domain_rect = shifted_rect(domain.x, domain.y, domain.width, domain.height, pad)?;
        let domain_color = fill(domain_fill(theme, domain_name))?
            .map(|color| opacity_color(color, DOMAIN_OPACITY))
            .transpose()?;
        let mut group =
            PositionedGroup::new(format!("domain-bg-{domain_name}"), SceneRole::Cluster);
        group.push(SceneItem::Rect(SceneRect {
            bounds: scene_box(domain_rect),
            radius: 0.0,
            paint: ScenePaint {
                fill: domain_color,
                stroke: None,
            },
        }));
        if let Some(native) = native {
            let accent_height = 4.0_f64.min(domain.height * 0.25);
            let accent_rect = shifted_rect(domain.x, domain.y, domain.width, accent_height, pad)?;
            group.push(SceneItem::Rect(SceneRect {
                bounds: scene_box(accent_rect),
                radius: 0.0,
                paint: ScenePaint {
                    fill: fill(native.domain_accent(domain_name))?,
                    stroke: None,
                },
            }));
        }
        groups.push(group);
    }

    // `RootViewportContext` does not expose `diagram_id`, so default to the caller's `"cynefin"`
    // seed when `layout.seed` is unset.
    let seed = resolve_seed(layout.seed, "cynefin");
    let fold_commands = build_fold_commands(
        layout.width,
        layout.height,
        seed,
        layout.boundary_amplitude,
        pad,
    )?;
    let horizontal_commands = build_horizontal_commands(
        layout.width,
        layout.height,
        seed + 100.0,
        layout.boundary_amplitude,
        pad,
    )?;
    let cliff_commands = build_cliff_commands(layout.width, layout.height, pad)?;
    let mut boundary_group = PositionedGroup::new("boundaries", SceneRole::Edge);
    if boundary_stroke.is_some() {
        let stroke_paint = ScenePaint {
            fill: None,
            stroke: boundary_stroke,
        };
        boundary_group.path(fold_commands, stroke_paint);
        boundary_group.path(horizontal_commands, stroke_paint);
    }
    if cliff_stroke.is_some() {
        boundary_group.path(
            cliff_commands,
            ScenePaint {
                fill: None,
                stroke: cliff_stroke,
            },
        );
    }
    groups.push(boundary_group);

    let cx = layout.width / 2.0;
    let cy = layout.height / 2.0;
    let [rx, ry] = if let Some(center) = layout
        .domain_layouts
        .iter()
        .find(|domain| native.is_some() && domain.name == DOMAIN_CONFUSION)
    {
        [center.width * 0.5, center.height * 0.5]
    } else {
        [layout.width, layout.height].map(|span| span * CONFUSION_RADIUS_FRACTION)
    };
    if !rx.is_finite() || !ry.is_finite() || rx < 0.0 || ry < 0.0 {
        return Err(unsupported("non-finite cynefin confusion geometry"));
    }
    if canonicalize_number(rx) > 0.0 && canonicalize_number(ry) > 0.0 {
        let mut confusion_group = PositionedGroup::new("confusion", SceneRole::Cluster);
        confusion_group.push(SceneItem::Ellipse(SceneEllipse {
            center: shifted_point(cx, cy, pad)?,
            radii: [rx, ry],
            paint: ScenePaint {
                fill: confusion_fill,
                stroke: confusion_stroke,
            },
        }));
        if let Some(native) = native {
            let accent_height = 4.0_f64.min(ry * 0.25);
            if canonicalize_number(accent_height) > 0.0 {
                let y_rel = -1.0 + accent_height / ry;
                let half_chord = rx * (1.0 - y_rel * y_rel).max(0.0).sqrt();
                if canonicalize_number(half_chord) > 0.0 {
                    let y_cut = cy - ry + accent_height;
                    confusion_group.path(
                        vec![
                            ScenePathCommand::MoveTo(shifted_point(cx - half_chord, y_cut, pad)?),
                            ScenePathCommand::ArcTo {
                                radii: [rx, ry],
                                x_axis_rotation_deg: 0.0,
                                large_arc: false,
                                clockwise: true,
                                end: shifted_point(cx + half_chord, y_cut, pad)?,
                            },
                            ScenePathCommand::Close,
                        ],
                        ScenePaint {
                            fill: fill(native.domain_accent(DOMAIN_CONFUSION))?,
                            stroke: None,
                        },
                    );
                }
            }
        }
        groups.push(confusion_group);
    }

    let mut label_group = PositionedGroup::new("domain-labels", SceneRole::Annotation);
    for domain_name in quadrant_domains() {
        work_meter.charge_emit_work(1)?;
        let Some(domain) = layout
            .domain_layouts
            .iter()
            .find(|item| item.name == *domain_name)
        else {
            continue;
        };
        let y = if layout.show_domain_descriptions {
            domain.cy - 30.0
        } else {
            domain.cy
        };
        let color = resolve_text_fill(
            style,
            CynefinTextRole::DomainLabel,
            layout,
            (domain.cx, y),
            None,
        )?;
        let [px, py] = shifted_point(domain.cx, y, pad)?;
        if let Some(text) = label_styled(
            domain_title(domain_name),
            Point::new(px, py),
            SceneTextAnchor::Middle,
            LabelBaseline::Middle,
            LabelStyle {
                family: title_family,
                size: domain_font_size,
                weight: title_weight,
                fill: color,
            }
            .with_font_style(FontStyle::Normal),
            measurer,
        )? {
            label_group.push_label(text);
        }
    }
    let confusion_label_y = if layout.show_domain_descriptions {
        cy - 10.0
    } else {
        cy
    };
    let confusion_label_color = resolve_text_fill(
        style,
        CynefinTextRole::DomainLabel,
        layout,
        (cx, confusion_label_y),
        None,
    )?;
    let [clx, cly] = shifted_point(cx, confusion_label_y, pad)?;
    if let Some(text) = label_styled(
        "Confusion",
        Point::new(clx, cly),
        SceneTextAnchor::Middle,
        LabelBaseline::Middle,
        LabelStyle {
            family: title_family,
            size: domain_font_size,
            weight: title_weight,
            fill: confusion_label_color,
        }
        .with_font_style(FontStyle::Normal),
        measurer,
    )? {
        label_group.push_label(text);
    }
    groups.push(label_group);

    if layout.show_domain_descriptions {
        let mut subtitle_group = PositionedGroup::new("domain-subtitles", SceneRole::Annotation);
        for domain_name in quadrant_domains() {
            work_meter.charge_emit_work(1)?;
            let Some(domain) = layout
                .domain_layouts
                .iter()
                .find(|item| item.name == *domain_name)
            else {
                continue;
            };
            let (model_text, practice) = domain_model_and_practice(domain_name);
            for (copy, y) in [(model_text, domain.cy - 10.0), (practice, domain.cy + 5.0)] {
                let color = resolve_text_fill(
                    style,
                    CynefinTextRole::Subtitle,
                    layout,
                    (domain.cx, y),
                    None,
                )?;
                let [px, py] = shifted_point(domain.cx, y, pad)?;
                if let Some(text) = label_styled(
                    copy,
                    Point::new(px, py),
                    SceneTextAnchor::Middle,
                    LabelBaseline::Middle,
                    LabelStyle {
                        family: body_family,
                        size: subtitle_font_size,
                        weight: None,
                        fill: color,
                    }
                    .with_font_style(FontStyle::Italic),
                    measurer,
                )? {
                    subtitle_group.push_label(text);
                }
            }
        }
        let disorder_y = cy + 8.0;
        let disorder_color = resolve_text_fill(
            style,
            CynefinTextRole::Subtitle,
            layout,
            (cx, disorder_y),
            None,
        )?;
        let [dx, dy] = shifted_point(cx, disorder_y, pad)?;
        if let Some(text) = label_styled(
            "Disorder",
            Point::new(dx, dy),
            SceneTextAnchor::Middle,
            LabelBaseline::Middle,
            LabelStyle {
                family: body_family,
                size: subtitle_font_size,
                weight: None,
                fill: disorder_color,
            }
            .with_font_style(FontStyle::Italic),
            measurer,
        )? {
            subtitle_group.push_label(text);
        }
        groups.push(subtitle_group);
    }

    if !layout.items.is_empty() {
        let item_border_css = native.map_or(theme.boundary_color.as_str(), |native| {
            native.item_border_color.as_str()
        });
        let item_border_color = fill(item_border_css)?;
        for (index, item) in layout.items.iter().enumerate() {
            work_meter.charge_emit_work(1)?;
            let base_fill = domain_fill(theme, &item.domain);
            let raw_fill = native.map_or(base_fill, |native| {
                native.item_fill(&item.domain, base_fill)
            });
            let opacity = if item.overflow {
                OVERFLOW_OPACITY
            } else {
                ITEM_OPACITY
            };
            let item_fill = fill(raw_fill)?
                .map(|color| opacity_color(color, opacity))
                .transpose()?;
            let item_stroke = item_border_color.map(|color| SceneStroke {
                dash: item.overflow.then_some([3.0, 2.0]),
                ..SceneStroke::new(color, 1.0)
            });
            let item_rect = shifted_rect(item.x, item.y, item.width, item.height, pad)?;
            let mut group = PositionedGroup::new(format!("item-{index}"), SceneRole::Node);
            group.push(SceneItem::Rect(SceneRect {
                bounds: scene_box(item_rect),
                radius: 4.0,
                paint: ScenePaint {
                    fill: item_fill,
                    stroke: item_stroke,
                },
            }));
            let raw_text_x = item.x + item.text_x;
            let raw_text_y = item.y + item.text_y;
            let text_color = resolve_text_fill(
                style,
                CynefinTextRole::Item,
                layout,
                (raw_text_x, raw_text_y),
                Some((raw_fill, opacity)),
            )?;
            let [tx, ty] = shifted_point(raw_text_x, raw_text_y, pad)?;
            if let Some(text) = label_styled(
                &item.label,
                Point::new(tx, ty),
                SceneTextAnchor::Middle,
                LabelBaseline::Middle,
                LabelStyle {
                    family: body_family,
                    size: item_font_size,
                    weight: label_weight,
                    fill: text_color,
                }
                .with_font_style(FontStyle::Normal),
                measurer,
            )? {
                group.push_label(text);
            }
            groups.push(group);
        }
    }

    let mut markers = Vec::new();
    if !layout.transitions.is_empty() {
        let arrow_color = fill(&theme.arrow_color)?;
        let arrow_stroke = arrow_color.map(|color| SceneStroke::new(color, theme.arrow_width));
        markers.push(SceneMarker {
            view_box: Some(SceneBox {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            }),
            reference: [9.0, 5.0],
            width: 6.0,
            height: 6.0,
            units: SceneMarkerUnits::StrokeWidth,
            orient: SceneMarkerOrient::AutoStartReverse,
            round_stroke: false,
            commands: &ARROW_MARKER_COMMANDS,
            paint: ScenePaint {
                fill: arrow_color,
                stroke: None,
            },
            extra_parts: &[],
            overflow_visible: None,
        });
        for (index, transition) in layout.transitions.iter().enumerate() {
            work_meter.charge_emit_work(1)?;
            let start = shifted_point(transition.x1, transition.y1, pad)?;
            let control = shifted_point(transition.cpx, transition.cpy, pad)?;
            let end = shifted_point(transition.x2, transition.y2, pad)?;
            let mut edge_group =
                PositionedGroup::new(format!("transition-{index}"), SceneRole::Edge);
            edge_group.path_with_markers(
                vec![
                    ScenePathCommand::MoveTo(start),
                    ScenePathCommand::QuadTo { control, end },
                ],
                ScenePaint {
                    fill: None,
                    stroke: arrow_stroke,
                },
                None,
                Some(SceneMarkerRef(0)),
            );
            groups.push(edge_group);

            if let Some(copy) = transition
                .label
                .as_deref()
                .filter(|value| !value.is_empty())
            {
                let (lx, ly) = if native.is_some() {
                    (
                        transition
                            .x1
                            .midpoint(transition.x2)
                            .midpoint(transition.cpx),
                        transition
                            .y1
                            .midpoint(transition.y2)
                            .midpoint(transition.cpy)
                            - 6.0,
                    )
                } else {
                    (transition.cpx, transition.cpy - 6.0)
                };
                let text_color = resolve_text_fill(
                    style,
                    CynefinTextRole::TransitionLabel,
                    layout,
                    (lx, ly),
                    None,
                )?;
                let [px, py] = shifted_point(lx, ly, pad)?;
                if let Some(text) = label_styled(
                    copy,
                    Point::new(px, py),
                    SceneTextAnchor::Middle,
                    LabelBaseline::Alphabetic,
                    LabelStyle {
                        family: body_family,
                        size: transition_font_size,
                        weight: label_weight,
                        fill: text_color,
                    }
                    .with_font_style(FontStyle::Normal),
                    measurer,
                )? {
                    let mut text_group = PositionedGroup::new(
                        format!("transition-label-{index}"),
                        SceneRole::EdgeLabel,
                    );
                    text_group.push_label(text);
                    groups.push(text_group);
                }
            }
        }
    }

    let title = model
        .title
        .as_deref()
        .filter(|value| !value.is_empty())
        .or_else(|| diagram_title.filter(|value| !value.is_empty()));
    if let Some(title) = title {
        let [tx, ty] = shifted_point(cx, -pad / 2.0, pad)?;
        let title_color = ink(style.text_fill(CynefinTextRole::Title))?;
        if let Some(text) = label_styled(
            title,
            Point::new(tx, ty),
            SceneTextAnchor::Middle,
            LabelBaseline::Middle,
            LabelStyle {
                family: title_family,
                size: title_font_size,
                weight: title_weight,
                fill: title_color,
            }
            .with_font_style(FontStyle::Normal),
            measurer,
        )? {
            let mut title_group = PositionedGroup::new("title", SceneRole::Annotation);
            title_group.push_label(text);
            groups.push(title_group);
        }
    }

    with_scene_and_markers(
        &groups,
        &markers,
        scene_viewport,
        SceneMetadata {
            title: model.acc_title.as_deref().filter(|value| !value.is_empty()),
            description: model.acc_descr.as_deref().filter(|value| !value.is_empty()),
        },
        work_meter,
        visit,
    )
}

fn is_valid_stroke_width(width: f64) -> bool {
    width.is_finite() && width >= 0.0
}

fn shifted_point(x: f64, y: f64, pad: f64) -> Result<[f64; 2]> {
    let sx = x + pad;
    let sy = y + pad;
    if !sx.is_finite() || !sy.is_finite() {
        return Err(unsupported("non-finite cynefin geometry"));
    }
    Ok([sx, sy])
}

fn shifted_rect(x: f64, y: f64, width: f64, height: f64, pad: f64) -> Result<Rect> {
    let [sx, sy] = shifted_point(x, y, pad)?;
    rect(sx, sy, width, height)
}

fn resolve_text_fill(
    style: &CynefinStyle,
    role: CynefinTextRole,
    layout: &CynefinDiagramLayout,
    at: (f64, f64),
    card: Option<(&str, f64)>,
) -> Result<SceneColor> {
    let css = style
        .text_fill_override(role, layout, at, card)
        .unwrap_or_else(|| style.text_fill(role));
    ink(css)
}

fn build_fold_commands(
    width: f64,
    height: f64,
    seed: f64,
    amplitude: f64,
    pad: f64,
) -> Result<Vec<ScenePathCommand>> {
    const SEGMENTS: usize = 7;
    let cx = width / 2.0;
    let seg_height = height / SEGMENTS as f64;
    let mut points = Vec::with_capacity(SEGMENTS + 1);
    for i in 0..=SEGMENTS {
        let jitter = seeded_random(seed + i as f64 * 17.0) * amplitude * 2.0 - amplitude;
        points.push((cx + jitter, i as f64 * seg_height));
    }
    let mut commands = Vec::with_capacity(SEGMENTS + 1);
    commands.push(ScenePathCommand::MoveTo(shifted_point(
        points[0].0,
        points[0].1,
        pad,
    )?));
    for (i, pair) in points.windows(2).enumerate() {
        let p0 = pair[0];
        let p1 = pair[1];
        let mid_y = (p0.1 + p1.1) / 2.0;
        let dir = if i.is_multiple_of(2) { 1.0 } else { -1.0 };
        let offset = amplitude * 1.5 * dir * seeded_random(seed + i as f64 * 31.0 + 7.0);
        commands.push(ScenePathCommand::CubicTo {
            control1: shifted_point(p0.0 + offset, mid_y, pad)?,
            control2: shifted_point(p1.0 - offset, mid_y, pad)?,
            end: shifted_point(p1.0, p1.1, pad)?,
        });
    }
    Ok(commands)
}

fn build_horizontal_commands(
    width: f64,
    height: f64,
    seed: f64,
    amplitude: f64,
    pad: f64,
) -> Result<Vec<ScenePathCommand>> {
    const SEGMENTS: usize = 7;
    let cy = height / 2.0;
    let seg_width = width / SEGMENTS as f64;
    let mut points = Vec::with_capacity(SEGMENTS + 1);
    for i in 0..=SEGMENTS {
        let jitter = seeded_random(seed + i as f64 * 23.0) * amplitude * 2.0 - amplitude;
        points.push((i as f64 * seg_width, cy + jitter));
    }
    let mut commands = Vec::with_capacity(SEGMENTS + 1);
    commands.push(ScenePathCommand::MoveTo(shifted_point(
        points[0].0,
        points[0].1,
        pad,
    )?));
    for (i, pair) in points.windows(2).enumerate() {
        let p0 = pair[0];
        let p1 = pair[1];
        let mid_x = (p0.0 + p1.0) / 2.0;
        let dir = if i.is_multiple_of(2) { 1.0 } else { -1.0 };
        let offset = amplitude * 1.5 * dir * seeded_random(seed + i as f64 * 37.0 + 11.0);
        commands.push(ScenePathCommand::CubicTo {
            control1: shifted_point(mid_x, p0.1 + offset, pad)?,
            control2: shifted_point(mid_x, p1.1 - offset, pad)?,
            end: shifted_point(p1.0, p1.1, pad)?,
        });
    }
    Ok(commands)
}

fn build_cliff_commands(width: f64, height: f64, pad: f64) -> Result<Vec<ScenePathCommand>> {
    let cx = width / 2.0;
    let top_y = height * 0.5;
    let bottom_y = height;
    let span = bottom_y - top_y;
    let amplitude = width * 0.03;
    Ok(vec![
        ScenePathCommand::MoveTo(shifted_point(cx, top_y, pad)?),
        ScenePathCommand::CubicTo {
            control1: shifted_point(cx + amplitude, top_y + span * 0.2, pad)?,
            control2: shifted_point(cx - amplitude * 1.5, top_y + span * 0.55, pad)?,
            end: shifted_point(cx + amplitude * 0.5, top_y + span * 0.75, pad)?,
        },
        ScenePathCommand::CubicTo {
            control1: shifted_point(cx - amplitude, top_y + span * 0.85, pad)?,
            control2: shifted_point(cx + amplitude * 0.3, top_y + span * 0.95, pad)?,
            end: shifted_point(cx, bottom_y, pad)?,
        },
    ])
}
