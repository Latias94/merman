use super::super::actor::{self, ActorPlacement};
#[cfg(feature = "rough-svg")]
use super::sketch::{ShapeStyle, UsecaseSketch, ellipse_path, outline_path};
use super::*;
use merman_model::families::usecase::UsecaseNode;
use merman_render_core::icon_registry::{
    IconIdScopePrefix, IconRenderRequest, mermaid_unknown_icon_svg, render_icon,
};
#[cfg(feature = "rough-svg")]
use merman_render_core::rough_svg::{RoughRectSpec, roughjs_paths_for_rect};
use merman_render_core::svg_xml::prepared_fragment::{self, FragmentEvent};
use std::ops::Range;

pub(super) fn write_dagre_helper(
    out: &mut impl SvgOutput,
    node: &LayoutNode,
    config: &merman_model::presentation::PresentationConfig,
) {
    let _ = write!(
        out,
        r#"<g class="label edgeLabel" id="{}" transform="translate({},{})"><rect width="0.1" height="0.1"/><g class="label" style="" transform="translate(0,0)"><rect/>"#,
        escape_attr(&node.id),
        fmt(node.x),
        fmt(node.y)
    );
    if config_bool(config, &["htmlLabels"]).unwrap_or(true) {
        out.push_str(r#"<foreignObject width="0" height="0"><div xmlns="http://www.w3.org/1999/xhtml" style="display:table-cell;white-space:nowrap;line-height:1.5;max-width:10px;text-align:center"><span class="nodeLabel"/></div></foreignObject>"#);
    } else {
        out.push_str(r#"<g><rect class="background" style="stroke: none"/><text y="-10.1" style=""><tspan class="text-outer-tspan row" x="0" y="-0.1em" dy="1.1em"/></text></g>"#);
    }
    out.push_str("</g></g>");
}

pub(super) fn write_empty_edge_label(
    out: &mut impl SvgOutput,
    id: &str,
    config: &merman_model::presentation::PresentationConfig,
) {
    let html = config_bool(config, &["htmlLabels"]).unwrap_or(true);
    let _ = write!(
        out,
        r#"<g class="edgeLabel"><g class="label" data-id="{}" transform="translate({},0)">"#,
        escape_attr(id),
        if html { "-2" } else { "0" }
    );
    if html {
        out.push_str(r#"<foreignObject width="4" height="0"><div xmlns="http://www.w3.org/1999/xhtml" class="labelBkg" style="display:table-cell;white-space:nowrap;line-height:1.5;max-width:200px;text-align:center"><span class="edgeLabel"/></div></foreignObject>"#);
    } else {
        out.push_str(r#"<text y="-10.1" text-anchor="middle"><tspan class="text-outer-tspan row" x="0" y="-0.1em" dy="1.1em" text-anchor="middle"/></text>"#);
    }
    out.push_str("</g></g>");
    if !html {
        // Empty createText returns only its text, leaving the background group beside edgeLabel.
        out.push_str(r#"<g><rect class="background" style="stroke: none"/></g>"#);
    }
}

pub(super) fn rect(
    out: &mut impl SvgOutput,
    class: &str,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    style: &str,
) {
    let _ = write!(
        out,
        r#"<rect class="{}" x="{}" y="{}" width="{}" height="{}" style="{}"/>"#,
        escape_attr(class),
        fmt(x),
        fmt(y),
        fmt(width),
        fmt(height),
        escape_attr(style)
    );
}

pub(super) fn write_box(
    out: &mut impl SvgOutput,
    class: &str,
    origin: (f64, f64),
    size: (f64, f64),
    style: &str,
    #[cfg(feature = "rough-svg")] sketch: Option<(&UsecaseSketch<'_>, &str)>,
    #[cfg(feature = "rough-svg")] translation: Vec2,
) -> Result<()> {
    #[cfg(feature = "rough-svg")]
    if let Some((sketch, id)) = sketch {
        let bounds = Rect::from_origin_size(origin, size);
        return sketch.write_shape(
            out,
            (class, id),
            ShapeStyle::Local(style),
            &outline_path(bounds.path_elements(0.1)),
            translation,
            true,
        );
    }
    rect(out, class, origin.0, origin.1, size.0, size.1, style);
    Ok(())
}

pub(super) struct UsecaseNodeRenderContext<'a> {
    pub(super) source: Option<&'a UsecaseNode>,
    pub(super) note: bool,
    pub(super) css_binding: &'a super::super::UsecaseCssBinding,
    pub(super) labels: UsecaseLabelRenderContext<'a>,
    pub(super) diagram_id: SvgId<'a>,
    pub(super) options: &'a UsecaseSvgContext<'a>,
    pub(super) canonical: bool,
    #[cfg(feature = "layout-shoal")]
    pub(super) actor_caption: Option<TransparentCanvasCaption>,
    #[cfg(feature = "rough-svg")]
    pub(super) sketch: Option<&'a UsecaseSketch<'a>>,
}

fn write_usecase_body(
    out: &mut impl SvgOutput,
    node: &LayoutNode,
    plan: &UsecaseNodePlan,
    context: &UsecaseNodeRenderContext<'_>,
) -> Result<()> {
    let style = &plan.source_style;
    if plan.ellipse {
        let business = context.source.is_some_and(|node| node.business);
        let class = if business {
            "basic label-container usecase-business-ellipse"
        } else {
            "basic label-container"
        };
        let size = node_shape_size(node, plan);
        let (rx, ry) = (size.width / 2.0, size.height / 2.0);
        match context {
            #[cfg(feature = "rough-svg")]
            UsecaseNodeRenderContext {
                sketch: Some(sketch),
                ..
            } => sketch.write_shape(
                out,
                (class, &node.id),
                ShapeStyle::Local(style),
                &ellipse_path(0.0, rx, ry),
                Vec2::new(node.x, node.y),
                true,
            )?,
            _ => {
                let _ = write!(
                    out,
                    r#"<ellipse class="{class}" cx="0" cy="0" rx="{}" ry="{}" style="{}"/>"#,
                    fmt(rx),
                    fmt(ry),
                    escape_attr(style)
                );
            }
        }
        if business {
            let label_width = plan.label.metrics.width.max(
                plan.stereotype
                    .as_ref()
                    .map_or(0.0, |label| label.metrics.width),
            );
            let (x1, x2) = (label_width / 2.0 + 2.0, rx - 2.0);
            let y1 = ry * (1.0 - (x1 / rx).powi(2)).max(0.0).sqrt();
            let y2 = -ry * (1.0 - (x2 / rx).powi(2)).max(0.0).sqrt();
            let _ = write!(
                out,
                r#"<path class="usecase-business-marker" d="M {} {} L {} {}" fill="none" style="{}"/>"#,
                fmt(x1),
                fmt(y1),
                fmt(x2),
                fmt(y2),
                escape_attr(style)
            );
        }
    } else {
        write_box(
            out,
            "basic label-container",
            (-node.width / 2.0, -node.height / 2.0),
            (node.width, node.height),
            style,
            #[cfg(feature = "rough-svg")]
            context.sketch.map(|sketch| (sketch, node.id.as_str())),
            #[cfg(feature = "rough-svg")]
            Vec2::new(node.x, node.y),
        )?;
    }
    Ok(())
}

pub(super) fn write_node<O: SvgOutput>(
    out: &mut O,
    node: &LayoutNode,
    plan: &UsecaseNodePlan,
    context: &UsecaseNodeRenderContext<'_>,
) -> Result<()> {
    let caption_kind = |class| {
        if context.canonical {
            UsecaseLabelKind::CenteredNode(class)
        } else {
            UsecaseLabelKind::PositionedNode(class)
        }
    };
    if let Some(actor) = context
        .source
        .filter(|node| node.kind == UsecaseNodeKind::Actor)
    {
        let _ = write!(
            out,
            r#"<rect class="usecase-actor-outline" x="{}" y="{}" width="{}" height="{}" opacity="0" aria-hidden="true"/>"#,
            fmt(-node.width / 2.0),
            fmt(-node.height / 2.0),
            fmt(node.width),
            fmt(node.height)
        );
        let placement = ActorPlacement::legacy(node.height);
        #[cfg(feature = "layout-shoal")]
        let placement = if context.canonical {
            ActorPlacement::canonical(plan, actor.actor_type).placement
        } else {
            placement
        };
        let glyph_y = placement.glyph_y;
        #[cfg(feature = "layout-shoal")]
        let actor_caption = context.actor_caption.and_then(|plate| {
            let caption = actor_caption_bounds(plan, placement.caption_top, context.css_binding)?;
            let _ = plate.write_footprint(
                out,
                plate.footprint(caption),
                "usecase-actor-caption-background",
            );
            Some(plate)
        });
        if let Some(stereotype) = &plan.stereotype {
            let labels = context.labels;
            #[cfg(feature = "layout-shoal")]
            let labels = {
                let preferred = if config_bool(labels.config, &["htmlLabels"]).unwrap_or(true) {
                    &context.css_binding.actor_text
                } else {
                    &context.css_binding.text
                };
                labels.with_caption_ink(actor_caption, preferred)
            };
            write_label(
                out,
                stereotype,
                caption_kind("label usecase-stereotype"),
                0.0,
                placement.caption_top + stereotype.metrics.height / 2.0,
                labels,
            );
        }
        let name = actor::name_bounds(plan, placement.caption_top);
        let labels = context.labels;
        #[cfg(feature = "layout-shoal")]
        let labels = labels.with_caption_ink(actor_caption, &context.css_binding.actor_text);
        write_label(
            out,
            &plan.label,
            caption_kind("label actor-label usecase-actor-label"),
            0.0,
            name.y0 + plan.label.metrics.height / 2.0,
            labels,
        );
        let variant = match actor.actor_type {
            UsecaseActorType::Normal => "shape usecase-actor-normal",
            UsecaseActorType::Hollow => "hollow",
            UsecaseActorType::Awesome => "awesome",
            UsecaseActorType::Icon => "icon",
        };
        let _ = write!(
            out,
            r#"<g class="usecase-actor-glyph usecase-actor-{variant}" transform="translate(0,{})" style="{}">"#,
            fmt(glyph_y),
            escape_attr(&plan.source_style)
        );
        let write_glyph = |out: &mut O, class: &str, outline: &str, filled: bool| -> Result<()> {
            #[cfg(feature = "rough-svg")]
            if let Some(sketch) = context.sketch {
                return sketch.write_shape(
                    out,
                    (class, &node.id),
                    ShapeStyle::Inherited(&plan.source_style),
                    outline,
                    Vec2::new(node.x, node.y + glyph_y),
                    filled,
                );
            }
            let fill = if filled { "" } else { r#" fill="none""# };
            let _ = write!(out, r#"<path class="{class}" d="{outline}"{fill}/>"#);
            Ok(())
        };
        match actor.actor_type {
            UsecaseActorType::Normal => {
                write_glyph(out, "usecase-actor-stick", actor::NORMAL, true)?;
            }
            UsecaseActorType::Hollow => {
                match context {
                    #[cfg(feature = "rough-svg")]
                    UsecaseNodeRenderContext {
                        sketch: Some(_), ..
                    } => {
                        let radius = actor::HOLLOW_HEAD_RADIUS;
                        let head = ellipse_path(actor::HOLLOW_HEAD_Y, radius, radius);
                        write_glyph(out, "usecase-actor-hollow-head", &head, false)?;
                    }
                    _ => {
                        let _ = write!(
                            out,
                            r#"<circle class="usecase-actor-hollow-head" cx="0" cy="{}" r="{}" fill="none"/>"#,
                            actor::HOLLOW_HEAD_Y,
                            actor::HOLLOW_HEAD_RADIUS,
                        );
                    }
                }
                write_glyph(out, "usecase-actor-hollow-body", actor::HOLLOW_BODY, false)?;
            }
            UsecaseActorType::Awesome => {
                write_glyph(
                    out,
                    "usecase-actor-awesome-silhouette",
                    actor::AWESOME,
                    true,
                )?;
            }
            UsecaseActorType::Icon => {
                match context {
                    #[cfg(feature = "rough-svg")]
                    UsecaseNodeRenderContext {
                        sketch: Some(_), ..
                    } => {
                        let frame = Rect::from_origin_size(
                            (-actor::ICON_WIDTH / 2.0, actor::ICON_Y),
                            (actor::ICON_WIDTH, actor::ICON_HEIGHT),
                        )
                        .to_rounded_rect(actor::ICON_CORNER);
                        let outline = outline_path(frame.path_elements(0.1));
                        write_glyph(out, "usecase-actor-icon-frame", &outline, true)?;
                    }
                    _ => {
                        let _ = write!(
                            out,
                            r#"<rect class="usecase-actor-icon-frame" x="{}" y="{}" width="{}" height="{}" rx="{}" ry="{}"/>"#,
                            -actor::ICON_WIDTH / 2.0,
                            actor::ICON_Y,
                            actor::ICON_WIDTH,
                            actor::ICON_HEIGHT,
                            actor::ICON_CORNER,
                            actor::ICON_CORNER
                        );
                    }
                }
                let icon = if let Some(registry) = context.options.icon_registry {
                    let work = context.options.work_meter;
                    let prefix = IconIdScopePrefix::from_parts(
                        &["usecase-", context.diagram_id.semantic_str(), "-"],
                        work,
                    )?;
                    render_icon(
                        registry,
                        IconRenderRequest {
                            icon_name: actor.icon.as_deref().unwrap_or(""),
                            width_px: 42.0,
                            height_px: 42.0,
                            fallback_prefix: Some("fa"),
                            id_scope: prefix.scope_parts(&[&actor.id], work)?,
                            effective_config: context.labels.config,
                            work_meter: work,
                        },
                    )?
                } else {
                    None
                };
                let fallback = icon.is_none();
                let icon = icon.unwrap_or_else(|| mermaid_unknown_icon_svg(42.0, 42.0));
                let _ = write!(
                    out,
                    r#"<g class="usecase-actor-icon-symbol{}" aria-hidden="true" transform="translate(-21,-23)"><g>{icon}</g></g>"#,
                    if fallback {
                        " usecase-actor-icon-fallback"
                    } else {
                        ""
                    }
                );
            }
        }
        if actor.business {
            let (center_y, radius): (f64, f64) = match actor.actor_type {
                UsecaseActorType::Hollow => (-23.0, 9.0),
                UsecaseActorType::Awesome => (-21.0, 13.0),
                _ => (-24.0, 12.0),
            };
            let angle = std::f64::consts::PI / 3.0;
            let (dx, dy) = (angle.cos(), -angle.sin());
            let offset = radius * 0.6;
            let chord = radius * 0.8;
            let (x, y) = (offset * -dy, center_y + offset * dx);
            let path = if actor.actor_type == UsecaseActorType::Icon {
                "M 12 -8 L 26 -26".into()
            } else {
                format!(
                    "M {} {} L {} {}",
                    fmt(x - chord * dx),
                    fmt(y - chord * dy),
                    fmt(x + chord * dx),
                    fmt(y + chord * dy)
                )
            };
            let _ = write!(
                out,
                r#"<path class="usecase-business-marker usecase-actor-business-marker" d="{path}" fill="none" style="stroke:inherit!important;stroke-width:inherit!important"/>"#
            );
        }
        out.push_str("</g>");
    } else if let Some(table) = &plan.table {
        write_box(
            out,
            "label-container usecase-json-border",
            (-node.width / 2.0, -node.height / 2.0),
            (node.width, node.height),
            &plan.source_style,
            #[cfg(feature = "rough-svg")]
            context.sketch.map(|sketch| (sketch, node.id.as_str())),
            #[cfg(feature = "rough-svg")]
            Vec2::new(node.x, node.y),
        )?;
        let inner_width = node.width - 2.0 * table.border_width;
        let left = -inner_width / 2.0;
        let top = -node.height / 2.0 + table.border_width;
        out.push_str(r#"<g class="usecase-json-table-grid">"#);
        rect(
            out,
            "usecase-json-cell usecase-json-title-cell",
            left,
            top,
            inner_width,
            table.title_height,
            &plan.source_style,
        );
        let title = "label usecase-json-title";
        write_label(
            out,
            &plan.label,
            if context.canonical {
                UsecaseLabelKind::CenteredNode(title)
            } else {
                UsecaseLabelKind::PositionedNode(title)
            },
            0.0,
            top + table.title_height / 2.0,
            context.labels,
        );
        let mut row_top = top + table.title_height;
        for (index, row) in table.rows.iter().enumerate() {
            out.checkpoint()?;
            let _ = write!(
                out,
                r#"<g class="usecase-json-row" data-row-index="{index}" transform="translate(0,{})">"#,
                fmt(row_top)
            );
            rect(
                out,
                "usecase-json-cell usecase-json-key-cell",
                left,
                0.0,
                table.key_width,
                row.height,
                &plan.source_style,
            );
            rect(
                out,
                "usecase-json-cell usecase-json-value-cell",
                left + table.key_width,
                0.0,
                table.value_width,
                row.height,
                &plan.source_style,
            );
            write_label(
                out,
                &row.key,
                UsecaseLabelKind::PositionedNode("label usecase-json-key"),
                left + table.key_width / 2.0,
                row.height / 2.0,
                context.labels,
            );
            write_label(
                out,
                &row.value,
                UsecaseLabelKind::PositionedNode("label usecase-json-value"),
                left + table.key_width + table.value_width / 2.0,
                row.height / 2.0,
                context.labels,
            );
            out.push_str("</g>");
            row_top += row.height;
        }
        out.push_str("</g>");
    } else {
        match context {
            #[cfg(feature = "rough-svg")]
            UsecaseNodeRenderContext {
                note: true,
                sketch: Some(sketch),
                ..
            } => write_box(
                out,
                "basic label-container outer-path",
                (-node.width / 2.0, -node.height / 2.0),
                (node.width, node.height),
                &plan.source_style,
                Some((sketch, &node.id)),
                Vec2::new(node.x, node.y),
            )?,
            UsecaseNodeRenderContext { note: true, .. } => {
                // note.ts uses a RoughJS rectangle even for classic/neo. At zero
                // roughness its fill and outline still remain separate SVG paths.
                #[cfg(feature = "rough-svg")]
                let randomness = operation_randomness(
                    context.options.operation,
                    context.css_binding.hand_drawn_seed,
                    "usecase-note",
                );
                let note_fill = context.css_binding.note.css();
                let note_stroke = context.css_binding.note_border.css();
                let style = escape_attr(&plan.source_style);
                #[cfg(feature = "rough-svg")]
                let paths = roughjs_paths_for_rect(RoughRectSpec {
                    x: -node.width / 2.0,
                    y: -node.height / 2.0,
                    w: node.width,
                    h: node.height,
                    stroke_width: 1.3,
                    work_meter: context.options.work_meter,
                    phase: merman_model::OperationPhase::Emit,
                    randomness: &randomness,
                });
                out.checkpoint()?;
                #[cfg(not(feature = "rough-svg"))]
                let (fill, stroke) = {
                    let path = crate::rect_path(
                        -node.width / 2.0,
                        -node.height / 2.0,
                        node.width,
                        node.height,
                    );
                    (path.clone(), path)
                };
                #[cfg(feature = "rough-svg")]
                let (fill, stroke) = paths.ok_or_else(|| Error::InvalidModel {
                    message: "failed to construct Usecase note geometry".into(),
                })?;
                let _ = write!(
                    out,
                    r#"<g class="basic label-container outer-path"><path d="{fill}" stroke="none" stroke-width="0" fill="{}" style="{style}"/><path d="{stroke}" stroke="{}" stroke-width="1.3" fill="none" stroke-dasharray="0 0" style="{style}"/></g>"#,
                    escape_attr(note_fill),
                    escape_attr(note_stroke)
                );
            }
            _ => write_usecase_body(out, node, plan, context)?,
        }
        let stereo_height = plan
            .stereotype
            .as_ref()
            .map_or(0.0, |label| label.metrics.height);
        let gap = if plan.stereotype.is_some() && context.source.is_some_and(|node| node.business) {
            2.0
        } else {
            0.0
        };
        let height = plan.label.metrics.height + stereo_height + gap;
        if let Some(stereotype) = &plan.stereotype {
            write_label(
                out,
                stereotype,
                caption_kind("label usecase-stereotype"),
                0.0,
                -height / 2.0 + stereo_height / 2.0,
                context.labels,
            );
        }
        let label_start = out.len();
        write_label(
            out,
            &plan.label,
            if context.note {
                caption_kind("label noteLabel")
            } else if context.canonical {
                let class = if context
                    .source
                    .is_some_and(|node| node.business && plan.ellipse)
                {
                    "label usecase-label"
                } else {
                    "label"
                };
                UsecaseLabelKind::CenteredNode(class)
            } else if context
                .source
                .is_some_and(|node| node.business && plan.ellipse)
            {
                UsecaseLabelKind::PositionedNode("label usecase-label")
            } else {
                UsecaseLabelKind::Node("label")
            },
            0.0,
            height / 2.0 - plan.label.metrics.height / 2.0,
            context.labels,
        );
        if plan.folded_stereotype {
            annotate_folded_stereotype(out, label_start)?;
        }
    }
    Ok(())
}

fn annotate_folded_stereotype(out: &mut impl SvgOutput, start: usize) -> Result<()> {
    // Match the first emitted label text node, as annotateUsecaseElements does.
    // The fragment is our own complete label group, so byte ranges can be applied
    // without reparsing the entire diagram or depending on literal label content.
    out.checkpoint()?;
    let fragment = &out.as_str()[start..];
    let annotation =
        folded_stereotype_annotation(fragment).map_err(|error| Error::InvalidModel {
            message: format!("invalid prepared Usecase stereotype label: {error}"),
        })?;
    match annotation {
        Some(StereotypeAnnotation::Html(range)) => {
            let open = start + range.start;
            let close = start + range.end;
            out.replace_range(close..close, "</span>")?;
            out.replace_range(open..open, "<span class=\"usecase-stereotype\">")?;
        }
        Some(StereotypeAnnotation::Svg(class_end)) => {
            let insertion = start + class_end;
            out.replace_range(insertion..insertion, " usecase-stereotype")?;
        }
        None => {}
    }
    Ok(())
}

enum StereotypeAnnotation {
    Html(Range<usize>),
    Svg(usize),
}

struct FirstChild {
    depth: usize,
    open: bool,
    seen: bool,
    text: Option<Range<usize>>,
}

impl FirstChild {
    fn new(depth: usize, empty: bool) -> Self {
        Self {
            depth,
            open: !empty,
            seen: false,
            text: None,
        }
    }

    fn is_parent_of(&self, depth: usize) -> bool {
        self.open && depth == self.depth + 1
    }

    fn observe(&mut self, depth: usize, event: &FragmentEvent<'_>) {
        if matches!(event, FragmentEvent::End(_)) {
            if depth == self.depth {
                self.open = false;
            }
        } else if !self.seen && self.is_parent_of(depth) {
            self.seen = true;
            if let FragmentEvent::Text(range) = event {
                self.text = Some(range.clone());
            }
        }
    }
}

#[derive(Clone, Copy)]
struct SvgWord {
    depth: usize,
    name_end: usize,
    class_end: Option<usize>,
}

fn folded_stereotype_annotation(fragment: &str) -> Result<Option<StereotypeAnnotation>> {
    let mut node_label: Option<FirstChild> = None;
    let mut paragraph: Option<FirstChild> = None;
    let mut open_tspans: Vec<SvgWord> = Vec::new();
    let mut first_word: Option<SvgWord> = None;

    prepared_fragment::visit(fragment, Some("class"), &mut |depth, event| {
        if let Some(label) = &mut node_label {
            label.observe(depth, &event);
        }
        if let Some(paragraph) = &mut paragraph {
            paragraph.observe(depth, &event);
        }
        match event {
            FragmentEvent::Start(tag) => {
                if node_label.is_none()
                    && tag.local_name == "span"
                    && tag
                        .attribute
                        .as_ref()
                        .is_some_and(|attribute| attribute.value == "nodeLabel")
                {
                    node_label = Some(FirstChild::new(depth, tag.empty));
                } else if tag.local_name == "p"
                    && paragraph.is_none()
                    && node_label
                        .as_ref()
                        .is_some_and(|label| label.is_parent_of(depth))
                {
                    paragraph = Some(FirstChild::new(depth, tag.empty));
                } else if node_label.is_none() && tag.local_name == "tspan" && !tag.empty {
                    open_tspans.try_reserve(1)?;
                    open_tspans.push(SvgWord {
                        depth,
                        name_end: tag.name_end,
                        class_end: tag.attribute.map(|attribute| attribute.value_end),
                    });
                }
            }
            FragmentEvent::End(_) => {
                if open_tspans.last().is_some_and(|tag| depth == tag.depth) {
                    open_tspans.pop();
                }
            }
            FragmentEvent::Text(_) => {
                if let Some(tag) = open_tspans.last()
                    && depth == tag.depth + 1
                    && first_word.is_none_or(|first| tag.name_end < first.name_end)
                {
                    first_word = Some(*tag);
                }
            }
            FragmentEvent::Other => {}
        }
        Ok(())
    })?;

    Ok(if let Some(container) = paragraph.or(node_label) {
        container.text.map(StereotypeAnnotation::Html)
    } else {
        first_word
            .and_then(|word| word.class_end)
            .map(StereotypeAnnotation::Svg)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_render_core::resources::{RenderResourcePolicy, ResourceLimitId};

    #[test]
    fn folded_stereotype_preserves_the_dom_edit_positions() {
        for (fragment, expected) in [
            (
                "<g xmlns:h='urn:h'><h:span h:class='nodeLab&#101;l'>before<div><p>nested</p></div><h:p>甲&amp;乙<![CDATA[tail]]>after</h:p><p>second</p></h:span></g>",
                "<g xmlns:h='urn:h'><h:span h:class='nodeLab&#101;l'>before<div><p>nested</p></div><h:p><span class=\"usecase-stereotype\">甲&amp;乙</span><![CDATA[tail]]>after</h:p><p>second</p></h:span></g>",
            ),
            (
                "<g><span class='nodeLabel'><p><![CDATA[甲&乙]]>&#32;after</p></span></g>",
                "<g><span class='nodeLabel'><p><span class=\"usecase-stereotype\"><![CDATA[甲&乙]]></span>&#32;after</p></span></g>",
            ),
            (
                "<g><span class='nodeLabel'>&#x7532;&amp;before<br/>after</span></g>",
                "<g><span class='nodeLabel'><span class=\"usecase-stereotype\">&#x7532;&amp;before</span><br/>after</span></g>",
            ),
            (
                "<g><tspan class='before'>SVG</tspan><span class='nodeLabel'><p><!--gap-->HTML</p><p>second</p></span></g>",
                "<g><tspan class='before'>SVG</tspan><span class='nodeLabel'><p><!--gap-->HTML</p><p>second</p></span></g>",
            ),
            (
                "<g><tspan class='outer'><tspan class='inner'>inner</tspan>tail</tspan></g>",
                "<g><tspan class='outer usecase-stereotype'><tspan class='inner'>inner</tspan>tail</tspan></g>",
            ),
            (
                "<g xmlns:s='urn:s'><tspan class='outer'><s:tspan s:class \t= 'a &amp; b'><![CDATA[]]></s:tspan><tspan class='next'>next</tspan></tspan></g>",
                "<g xmlns:s='urn:s'><tspan class='outer'><s:tspan s:class \t= 'a &amp; b usecase-stereotype'><![CDATA[]]></s:tspan><tspan class='next'>next</tspan></tspan></g>",
            ),
            (
                "<g><tspan>missing class</tspan><tspan class='next'>next</tspan></g>",
                "<g><tspan>missing class</tspan><tspan class='next'>next</tspan></g>",
            ),
        ] {
            let prefix = "<!--图-->";
            let mut output = format!("{prefix}{fragment}");
            annotate_folded_stereotype(&mut output, prefix.len()).unwrap();
            assert_eq!(output, format!("{prefix}{expected}"));
            roxmltree::Document::parse(&output).unwrap();
        }
    }

    #[test]
    fn folded_stereotype_keeps_xml_and_sink_failure_order() {
        let malformed = "<g><span class='nodeLabel'><p>first</p></span><p>&nbsp;</p></g>";
        let mut output = malformed.to_owned();
        assert!(matches!(
            annotate_folded_stereotype(&mut output, 0),
            Err(Error::InvalidModel { message })
                if message.starts_with("invalid prepared Usecase stereotype label:")
        ));
        assert_eq!(output, malformed);

        let meter = OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxSvgBytes, malformed.len() - 1)
                .unwrap(),
        );
        let mut output = BoundedSvgOutput::new(&meter);
        output.push_str(malformed);
        assert!(matches!(
            annotate_folded_stereotype(&mut output, 0),
            Err(Error::ResourceLimitExceeded(limit)) if limit.limit == "max_svg_bytes"
        ));

        let fragment = "<g><span class='nodeLabel'><p>甲</p></span></g>";
        let closed = "<g><span class='nodeLabel'><p>甲</span></p></span></g>";
        let expected = "<g><span class='nodeLabel'><p><span class=\"usecase-stereotype\">甲</span></p></span></g>";
        for bound in [closed.len(), expected.len() - 1, expected.len()] {
            let meter = OperationWorkMeter::new(
                RenderResourcePolicy::unbounded_for_trusted_input()
                    .with_limit(ResourceLimitId::MaxSvgBytes, bound)
                    .unwrap(),
            );
            let mut output = BoundedSvgOutput::new(&meter);
            output.push_str(fragment);
            if bound == expected.len() {
                annotate_folded_stereotype(&mut output, 0).unwrap();
                assert_eq!(output.as_str(), expected);
            } else {
                assert!(matches!(
                    annotate_folded_stereotype(&mut output, 0),
                    Err(Error::ResourceLimitExceeded(limit))
                        if limit.limit == "max_svg_bytes" && limit.actual == expected.len()
                ));
                assert_eq!(output.as_str(), closed);
            }
        }
    }
}
