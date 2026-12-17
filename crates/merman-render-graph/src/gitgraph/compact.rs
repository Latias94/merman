use std::collections::HashMap;

use euclid::{default::Point2D, point2};
use merman_model::{
    OperationPhase, families::git_graph::GitGraphDiagramModel, text::is_xml_1_0_char,
};
use merman_render_core::{
    Result,
    config::{ConfigLookup, config_diagram_look, value_at},
    entities::decode_mermaid_entities_for_render_text,
    mermaid_style::{parse_css_absolute_length_px, strip_css_important},
    number_format::canonicalize_number,
    paint_scene::{
        PaintScene, SceneBox, SceneCircle, SceneColor, SceneFontFamily, SceneItem, SceneLineCap,
        SceneMetadata, ScenePaint, ScenePathCommand, SceneRect, SceneRole, SceneStroke, SceneText,
        SceneTextAnchor, SceneTextBaseline, SceneTextStyle, SceneViewport,
        positioned::{PositionedGroup, fill, opacity_color, unsupported, with_scene},
    },
    resources::OperationWorkMeter,
    text::{
        FontStyle, ParsedCssFontStack, TextMeasurer, TextStyle, parse_css_font_stack,
        resolve_css_font_weight,
    },
};
use merman_theme_contract::v2::Color;

use super::{
    GitGraphDiagramLayout, GitGraphSvgContext, GitGraphTypographyThemePlan,
    layout::{gitgraph_branch_label_rows, resolve_gitgraph_title},
    svg::{
        finish_gitgraph_viewport,
        paint::{
            BranchPaint, CommitGlyph, CommitLabelPaint, GitGraphPaint, NATIVE_REVERSE_STROKE_WIDTH,
            PaintCircle, PaintRect, TAG_HOLE_RADIUS, TagPaint, paint_gitgraph_geometry,
        },
    },
    typography::gitgraph_commit_label_is_visible,
};

#[cfg(test)]
mod tests;

/// Projects prepared GitGraph paint using the SVG writer's geometry and viewport policy.
#[allow(clippy::too_many_arguments)]
pub fn with_gitgraph_compact_scene<T>(
    layout: &GitGraphDiagramLayout,
    model: &GitGraphDiagramModel,
    typography: &GitGraphTypographyThemePlan,
    effective_config: &dyn ConfigLookup,
    diagram_title: Option<&str>,
    measurer: &dyn TextMeasurer,
    context: &GitGraphSvgContext<'_>,
    canvas: Option<SceneColor>,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    let work = context.work_meter;
    work.checkpoint(OperationPhase::Emit)?;
    if config_diagram_look(effective_config).is_hand_drawn() {
        crate::require_rough_svg("gitGraph", true)?;
        return Err(unsupported("GitGraph hand-drawn look"));
    }
    if let Some(css) = value_at(effective_config, &["themeCSS"]).and_then(serde_json::Value::as_str)
    {
        work.charge_emit_work(css.len())?;
        if !matches!(css.trim(), "" | "{ /* ERROR: Unbalanced CSS */ }") {
            return Err(unsupported("GitGraph authored theme CSS"));
        }
    }
    if typography.native().is_some_and(|theme| {
        theme.data.ink.is_empty() || theme.data.fill.is_empty() || theme.data.fill_ink.is_empty()
    }) {
        return Err(unsupported("GitGraph empty native palette"));
    }
    let canvas = canvas.map(checked_color).transpose()?;
    let metadata = SceneMetadata {
        title: model.acc_title.as_deref().filter(|text| !text.is_empty()),
        description: model.acc_descr.as_deref().filter(|text| !text.is_empty()),
    };
    for text in [
        model.title.as_deref(),
        diagram_title,
        metadata.title,
        metadata.description,
    ]
    .into_iter()
    .flatten()
    {
        work.charge_emit_work(1 + text.len().div_ceil(32))?;
    }
    let title = resolve_gitgraph_title(model, diagram_title);
    let decoded = decode_labels(layout, title, work)?;
    let acc_title = sanitize_metadata(metadata.title, work)?;
    let acc_descr = sanitize_metadata(metadata.description, work)?;
    let metadata = SceneMetadata {
        title: acc_title.as_deref(),
        description: acc_descr.as_deref(),
    };

    let body_stack = font_stack(typography.css_binding().common.font_family(), work)?;
    let body = scene_fonts(&body_stack);
    let title_style = title.map(|_| typography.title_style());
    let title_stack = title_style
        .as_ref()
        .and_then(|style| style.font_family.as_deref())
        .map(|family| font_stack(family, work))
        .transpose()?;
    let title_fonts = title_stack.as_ref().map(scene_fonts);
    let mut scene = CompactGitGraph {
        typography,
        body: &body,
        decoded: &decoded,
        work,
        groups: Vec::new(),
    };
    let bounds =
        paint_gitgraph_geometry(layout, typography, measurer, work, |part| scene.paint(part))?;
    let (spec, title) = finish_gitgraph_viewport(
        bounds,
        layout,
        typography,
        effective_config,
        title,
        measurer,
    )?;
    let view_box = context
        .viewport
        .plan(spec)
        .map_err(|_| unsupported("GitGraph viewport geometry"))?
        .view_box()
        .ok_or_else(|| unsupported("GitGraph viewBox"))?;
    let [x, y] = scene_point(point2(view_box.min_x, view_box.min_y))?;
    let [width, height] = scene_point(point2(view_box.width, view_box.height))?;
    if width <= 0.0 || height <= 0.0 {
        return Err(unsupported("GitGraph viewport dimensions"));
    }
    let viewport = SceneViewport {
        view_box: SceneBox {
            x,
            y,
            width,
            height,
        },
        width,
        height,
        canvas,
    };
    if let Some((title, style)) = title.zip(title_style) {
        let [x, y] = title.position;
        let fill = match typography.native() {
            Some(theme) => solid(theme.title),
            None => scene.ink(typography.css_binding().common.text_color())?,
        };
        let mut group = PositionedGroup::new("title", SceneRole::Annotation);
        let style = scene_text_style(&style, title_fonts.as_deref().unwrap_or(&body), fill, work)?;
        push_text(
            &mut group,
            decoded_text(&decoded, title.text),
            point2(x, y),
            SceneTextAnchor::Middle,
            SceneTextBaseline::Alphabetic,
            style,
            work,
        )?;
        scene.groups.push(group);
    }
    with_scene(&scene.groups, viewport, metadata, work, visit)
}

struct CompactGitGraph<'a> {
    typography: &'a GitGraphTypographyThemePlan,
    body: &'a [SceneFontFamily<'a>],
    decoded: &'a HashMap<&'a str, String>,
    work: &'a OperationWorkMeter,
    groups: Vec<PositionedGroup<'a>>,
}

impl<'a> CompactGitGraph<'a> {
    fn paint(&mut self, part: GitGraphPaint<'a>) -> Result<()> {
        match part {
            GitGraphPaint::Begin(_) | GitGraphPaint::End => Ok(()),
            GitGraphPaint::Branch(branch) => self.branch(branch),
            GitGraphPaint::Arrow { slot, path } => self.arrow(slot, path),
            GitGraphPaint::Glyph { slot, glyph, id } => self.glyph(slot, glyph, id),
            GitGraphPaint::CommitLabel(label) => self.commit_label(label),
            GitGraphPaint::Tag(tag) => self.tag(tag),
        }
    }

    fn branch(&mut self, branch: BranchPaint<'a>) -> Result<()> {
        let index = branch.color_index;
        if !index.is_finite() || index < 0.0 || index.fract() != 0.0 {
            return Err(unsupported("GitGraph branch color index"));
        }
        let slot = index as usize;
        let binding = self.typography.css_binding();
        let (stroke, card, text_fill) = if let Some(theme) = self.typography.native() {
            (
                Some(stroke(solid(theme.data.ink(slot)), theme.connector_width)?),
                filled(solid(theme.data.fill(slot))),
                solid(theme.data.fill_ink(slot)),
            )
        } else {
            if binding.look_is_neo
                && (binding.use_redux_geometry || has_filter(&binding.drop_shadow))
            {
                return Err(unsupported("GitGraph branch label filter"));
            }
            let numbered = binding.numbered_paint(slot);
            if numbered.is_some() && binding.sources.use_neo_theme && binding.sources.use_gradient {
                return Err(unsupported("GitGraph branch label gradient"));
            }
            let card = match numbered.as_ref().and_then(|paint| paint.card.as_ref()) {
                Some(card) => ScenePaint {
                    fill: self.fill(card.fill)?,
                    stroke: card
                        .stroke
                        .map(|color| self.stroke(color, &binding.stroke_width))
                        .transpose()?
                        .flatten(),
                },
                None => ScenePaint {
                    fill: self.fill(binding.common.text_color())?,
                    stroke: None,
                },
            };
            (
                self.stroke(binding.branch_stroke(), &binding.stroke_width)?,
                card,
                self.ink(numbered.map_or(binding.common.text_color(), |paint| paint.branch_text))?,
            )
        };

        let mut group = PositionedGroup::new("branch", SceneRole::Cluster);
        let [start, end] = branch.ends.map(scene_point);
        let (start, end) = (start?, end?);
        if let Some(mut stroke) = stroke.filter(|stroke| stroke.width > 0.0 && start != end) {
            stroke.dash = Some(if binding.sources.use_color_gen {
                [4.0, 2.0]
            } else {
                [2.0, 2.0]
            });
            group.line(start, end, stroke);
        }
        // Use the same separately rounded coordinates as the SVG rectangle and its translation.
        let mut card = scene_rect(branch.rect, branch.radius, card)?;
        if let Some(translation) = branch.translation {
            let [x, y] = scene_point(translation.to_point())?;
            card.bounds.x += x;
            card.bounds.y += y;
        }
        group.push(SceneItem::Rect(card));

        let style = self.typography.rendered_branch_label_style(Some(slot));
        let style = scene_text_style(&style, self.body, text_fill, self.work)?;
        let rows = branch.rows.into_iter().filter(|row| !row.is_empty());
        let span = rows.clone().count().saturating_sub(1) as f64;
        let center = card.bounds.y + card.bounds.height / 2.0;
        let x = canonicalize_number(branch.text_origin.x);
        // ResvgSafe centers the visible tspans on the card; empty tspans never advance a row.
        for (row, text) in rows.enumerate() {
            let y = center + (row as f64 - span / 2.0) * style.size;
            push_text(
                &mut group,
                decoded_text(self.decoded, text),
                point2(x, y),
                SceneTextAnchor::Start,
                SceneTextBaseline::Central,
                style,
                self.work,
            )?;
        }
        self.groups.push(group);
        Ok(())
    }

    fn arrow(&mut self, slot: usize, path: &str) -> Result<()> {
        let stroke = if let Some(theme) = self.typography.native() {
            Some(stroke(solid(theme.data.ink(slot)), theme.connector_width)?)
        } else {
            let binding = self.typography.css_binding();
            if let Some(paint) = binding.numbered_paint(slot) {
                self.stroke(paint.commit_stroke, binding.arrow_stroke_width())?
            } else {
                None
            }
        };
        if let Some(mut stroke) = stroke.filter(|stroke| stroke.width > 0.0) {
            stroke.line_cap = SceneLineCap::Round;
            let mut group = PositionedGroup::new("arrow", SceneRole::Edge);
            group.path(
                route_commands(path, self.work)?,
                ScenePaint {
                    fill: None,
                    stroke: Some(stroke),
                },
            );
            self.groups.push(group);
        }
        Ok(())
    }

    fn glyph(&mut self, slot: usize, glyph: CommitGlyph, id: &str) -> Result<()> {
        if self.typography.native().is_none() && commit_id_collides_with_builtin_css(id, self.work)?
        {
            return Err(unsupported(
                "GitGraph commit id collides with built-in CSS class",
            ));
        }
        let mut group = PositionedGroup::new("commit", SceneRole::Node);
        match glyph {
            CommitGlyph::Normal(outer) => {
                push_circle(&mut group, outer, self.commit_paint(slot)?)?;
            }
            CommitGlyph::Merge(outer, inner) => {
                push_circle(&mut group, outer, self.commit_paint(slot)?)?;
                push_circle(&mut group, inner, self.commit_state_paint(slot)?)?;
            }
            CommitGlyph::Highlight(outer, inner) => {
                let highlight = self.highlight_paint(slot)?;
                group.push(SceneItem::Rect(scene_rect(outer, 0.0, highlight)?));
                let inner_paint = self.commit_state_paint(slot)?;
                group.push(SceneItem::Rect(scene_rect(inner, 0.0, inner_paint)?));
            }
            CommitGlyph::Reverse(outer, lines) => {
                push_circle(&mut group, outer, self.commit_paint(slot)?)?;
                let binding = self.typography.css_binding();
                let paint = if let Some(theme) = self.typography.native() {
                    ScenePaint {
                        fill: None,
                        stroke: Some(stroke(solid(theme.node), NATIVE_REVERSE_STROKE_WIDTH)?),
                    }
                } else {
                    let state = binding.commit_state_fill();
                    ScenePaint {
                        fill: self.fill(state)?,
                        stroke: self.stroke(state, binding.reverse_stroke_width())?,
                    }
                };
                let mut commands = Vec::with_capacity(4);
                for [start, end] in lines {
                    commands.push(ScenePathCommand::MoveTo(scene_point(start)?));
                    commands.push(ScenePathCommand::LineTo(scene_point(end)?));
                }
                group.path(commands, paint);
            }
            CommitGlyph::CherryPick(outer, dots, lines) => {
                let (outer_paint, detail) = if let Some(theme) = self.typography.native() {
                    (filled(solid(theme.data.ink(slot))), solid(theme.node))
                } else {
                    (
                        ScenePaint {
                            fill: self.fill(self.bullet_fill())?,
                            stroke: None,
                        },
                        self.ink(self.typography.css_binding().cherry_pick_detail())?,
                    )
                };
                push_circle(&mut group, outer, outer_paint)?;
                for dot in dots {
                    push_circle(&mut group, dot, filled(detail))?;
                }
                for [start, end] in lines {
                    group.line(
                        scene_point(start)?,
                        scene_point(end)?,
                        SceneStroke::new(detail, 1.0),
                    );
                }
            }
        }
        self.groups.push(group);
        Ok(())
    }

    fn commit_paint(&self, slot: usize) -> Result<ScenePaint> {
        let binding = self.typography.css_binding();
        Ok(if let Some(theme) = self.typography.native() {
            let ink = solid(theme.data.ink(slot));
            ScenePaint {
                fill: Some(ink),
                stroke: Some(SceneStroke::new(ink, 1.0)),
            }
        } else if let Some(paint) = binding.numbered_paint(slot) {
            ScenePaint {
                fill: self.fill(paint.commit_fill.unwrap_or_else(|| self.bullet_fill()))?,
                stroke: self.stroke(paint.commit_stroke, "1")?,
            }
        } else {
            ScenePaint {
                fill: self.fill(self.bullet_fill())?,
                stroke: None,
            }
        })
    }

    fn commit_state_paint(&self, slot: usize) -> Result<ScenePaint> {
        Ok(if let Some(theme) = self.typography.native() {
            ScenePaint {
                fill: Some(solid(theme.node)),
                stroke: Some(SceneStroke::new(solid(theme.data.ink(slot)), 1.0)),
            }
        } else {
            let fill = self.fill(self.typography.css_binding().commit_state_fill())?;
            ScenePaint {
                fill,
                stroke: fill.map(|ink| SceneStroke::new(ink, 1.0)),
            }
        })
    }

    fn highlight_paint(&self, slot: usize) -> Result<ScenePaint> {
        if self.typography.native().is_some() {
            return self.commit_paint(slot);
        }
        Ok(
            if let Some(paint) = self.typography.css_binding().numbered_paint(slot) {
                ScenePaint {
                    fill: self.fill(paint.highlight_fill)?,
                    stroke: self.stroke(paint.highlight_stroke, "1")?,
                }
            } else {
                ScenePaint {
                    fill: self.fill(self.bullet_fill())?,
                    stroke: None,
                }
            },
        )
    }

    fn bullet_fill(&self) -> &str {
        let binding = self.typography.css_binding();
        if binding.sources.use_color_gen && binding.theme_color_limit > 0 {
            &binding.node_border
        } else {
            binding.common.text_color()
        }
    }

    fn commit_label(&mut self, label: CommitLabelPaint<'a>) -> Result<()> {
        let binding = self.typography.css_binding();
        let (backplate, text_fill) = if let Some(theme) = self.typography.native() {
            (Some(solid(theme.node)), solid(theme.muted))
        } else {
            let (background, opacity) = binding.commit_label_backplate();
            let backplate = self
                .fill(background)?
                .map(|fill| opacity_color(fill, opacity.unwrap_or(1.0)))
                .transpose()?;
            (backplate, self.ink(binding.commit_label_fill())?)
        };
        let mut group = PositionedGroup::new("commit-label", SceneRole::Annotation);
        if let Some(effects) = label.transform.scene_effects()? {
            group = group.with_effects(effects);
        }
        group.push(SceneItem::Rect(scene_rect(
            label.rect,
            0.0,
            ScenePaint {
                fill: backplate,
                stroke: None,
            },
        )?));
        let mut style = self.typography.commit_label_style();
        style.font_size = self
            .typography
            .compact_commit_label_size()
            .ok_or_else(|| unsupported("GitGraph commit label font size"))?;
        let style = scene_text_style(&style, self.body, text_fill, self.work)?;
        push_text(
            &mut group,
            decoded_text(self.decoded, label.text),
            label.position,
            SceneTextAnchor::Start,
            SceneTextBaseline::Alphabetic,
            style,
            self.work,
        )?;
        self.groups.push(group);
        Ok(())
    }

    fn tag(&mut self, tag: TagPaint<'a>) -> Result<()> {
        let (card, hole, text_fill) = if let Some(theme) = self.typography.native() {
            (
                ScenePaint {
                    fill: Some(solid(theme.callout)),
                    stroke: Some(stroke(solid(theme.border), theme.stroke_width)?),
                },
                solid(theme.node),
                solid(theme.callout_text),
            )
        } else {
            let binding = self.typography.css_binding();
            if binding.sources.use_color_gen && has_filter(&binding.drop_shadow) {
                return Err(unsupported("GitGraph tag label filter"));
            }
            let (fill, stroke) = binding.tag_backplate();
            (
                ScenePaint {
                    fill: self.fill(fill)?,
                    stroke: self.stroke(stroke, "1")?,
                },
                self.ink(binding.common.text_color())?,
                self.ink(&binding.tag_label_color)?,
            )
        };
        let mut group = PositionedGroup::new("tag", SceneRole::Annotation);
        if let Some(effects) = tag.transform.scene_effects()? {
            group = group.with_effects(effects);
        }
        group.polygon(
            tag.points
                .into_iter()
                .map(scene_point)
                .collect::<Result<_>>()?,
            card,
        );
        push_circle(
            &mut group,
            PaintCircle {
                center: tag.hole,
                radius: TAG_HOLE_RADIUS,
            },
            filled(hole),
        )?;
        if !tag.text.is_empty() {
            let mut style = self.typography.tag_label_style();
            style.font_size = self
                .typography
                .compact_tag_label_size()
                .ok_or_else(|| unsupported("GitGraph tag label font size"))?;
            let style = scene_text_style(&style, self.body, text_fill, self.work)?;
            if let Some(effects) = tag.text_transform.scene_effects()? {
                self.groups.push(group);
                group =
                    PositionedGroup::new("tag-label", SceneRole::Annotation).with_effects(effects);
            }
            push_text(
                &mut group,
                decoded_text(self.decoded, tag.text),
                tag.position,
                SceneTextAnchor::Start,
                SceneTextBaseline::Alphabetic,
                style,
                self.work,
            )?;
        }
        self.groups.push(group);
        Ok(())
    }

    fn fill(&self, token: &str) -> Result<Option<SceneColor>> {
        self.work.charge_emit_work(1 + token.len().div_ceil(32))?;
        fill(token)
            .map_err(|_| unsupported("GitGraph unresolved paint"))?
            .map(checked_color)
            .transpose()
    }

    fn ink(&self, token: &str) -> Result<SceneColor> {
        Ok(self.fill(token)?.unwrap_or(SceneColor {
            red: 0.0,
            green: 0.0,
            blue: 0.0,
            alpha: 0.0,
        }))
    }

    fn stroke(&self, color: &str, width: &str) -> Result<Option<SceneStroke>> {
        self.work.charge_emit_work(1 + width.len().div_ceil(32))?;
        let width = parse_css_absolute_length_px(width)
            .ok_or_else(|| unsupported("GitGraph stroke width"))?;
        self.fill(color)?
            .map(|color| stroke(color, width))
            .transpose()
    }
}

fn has_filter(token: &str) -> bool {
    let token = strip_css_important(token);
    !token.is_empty() && !token.eq_ignore_ascii_case("none")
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

fn checked_color(color: SceneColor) -> Result<SceneColor> {
    if [color.red, color.green, color.blue]
        .into_iter()
        .all(|channel| (0.0..=255.0).contains(&channel))
        && (0.0..=1.0).contains(&color.alpha)
    {
        Ok(color)
    } else {
        Err(unsupported("GitGraph color channels"))
    }
}

fn stroke(color: SceneColor, width: f64) -> Result<SceneStroke> {
    if (width as f32).is_finite() && width >= 0.0 {
        Ok(SceneStroke::new(color, canonicalize_number(width)))
    } else {
        Err(unsupported("GitGraph stroke width"))
    }
}

fn filled(color: SceneColor) -> ScenePaint {
    ScenePaint {
        fill: Some(color),
        stroke: None,
    }
}

fn scene_point(point: Point2D<f64>) -> Result<[f64; 2]> {
    if (point.x as f32).is_finite() && (point.y as f32).is_finite() {
        Ok(point.map(canonicalize_number).to_array())
    } else {
        Err(unsupported("GitGraph non-finite geometry"))
    }
}

fn scene_rect(rect: PaintRect, radius: f64, paint: ScenePaint) -> Result<SceneRect> {
    let [x, y] = scene_point(rect.origin)?;
    let [width, height] = scene_point(rect.size.to_point())?;
    if width < 0.0 || height < 0.0 {
        return Err(unsupported("GitGraph label dimensions"));
    }
    Ok(SceneRect {
        bounds: SceneBox {
            x,
            y,
            width,
            height,
        },
        radius,
        paint,
    })
}

fn push_circle(
    group: &mut PositionedGroup<'_>,
    circle: PaintCircle,
    paint: ScenePaint,
) -> Result<()> {
    group.push(SceneItem::Circle(SceneCircle {
        center: scene_point(circle.center)?,
        radius: circle.radius,
        paint,
    }));
    Ok(())
}

fn font_stack(css: &str, work: &OperationWorkMeter) -> Result<ParsedCssFontStack> {
    work.charge_emit_work(1 + css.len().div_ceil(32))?;
    parse_css_font_stack(strip_css_important(css)).ok_or_else(|| unsupported("GitGraph font stack"))
}

fn scene_fonts(stack: &ParsedCssFontStack) -> Vec<SceneFontFamily<'_>> {
    stack
        .resolved_families()
        .map(|(name, generic)| {
            generic.map_or(SceneFontFamily::Named(name), SceneFontFamily::Generic)
        })
        .collect()
}

fn scene_text_style<'a>(
    style: &TextStyle,
    families: &'a [SceneFontFamily<'a>],
    fill: SceneColor,
    work: &OperationWorkMeter,
) -> Result<SceneTextStyle<'a>> {
    let weight = style
        .font_weight
        .as_deref()
        .map(|weight| {
            work.charge_emit_work(1 + weight.len().div_ceil(32))?;
            resolve_css_font_weight(weight, 400).ok_or_else(|| unsupported("GitGraph font weight"))
        })
        .transpose()?;
    let size = canonicalize_number(style.font_size);
    if !(style.font_size as f32).is_finite()
        || style.font_size < 0.0
        || (style.font_size > 0.0 && size == 0.0)
    {
        return Err(unsupported("GitGraph font size"));
    }
    Ok(SceneTextStyle {
        families,
        size,
        weight,
        style: FontStyle::Normal,
        fill,
    })
}

fn push_text<'a>(
    group: &mut PositionedGroup<'a>,
    text: &'a str,
    position: Point2D<f64>,
    anchor: SceneTextAnchor,
    baseline: SceneTextBaseline,
    style: SceneTextStyle<'a>,
    work: &OperationWorkMeter,
) -> Result<()> {
    if style.size > 0.0 && !text.is_empty() {
        check_text(text, work)?;
        group.push(SceneItem::Text(SceneText {
            text,
            position: scene_point(position)?,
            dy: 0.0,
            anchor,
            baseline,
            style,
            reserved_bounds: None,
        }));
    }
    Ok(())
}

fn commit_id_collides_with_builtin_css(id: &str, work: &OperationWorkMeter) -> Result<bool> {
    work.charge_emit_work(1 + id.len().div_ceil(32))?;
    Ok(id.split_ascii_whitespace().any(|token| {
        if matches!(
            token,
            "commit"
                | "commit-bullets"
                | "commit-id"
                | "commit-msg"
                | "branch-label"
                | "commit-merge"
                | "commit-reverse"
                | "commit-highlight-outer"
                | "commit-highlight-inner"
                | "tag-label"
                | "tag-label-bkg"
                | "commit-label"
                | "commit-label-bkg"
                | "arrow"
        ) {
            return true;
        }
        for prefix in [
            "commit",
            "commit-highlight",
            "branch-label",
            "label",
            "arrow",
        ] {
            if let Some(rest) = token.strip_prefix(prefix)
                && !rest.is_empty()
                && rest.bytes().all(|byte| byte.is_ascii_digit())
            {
                return true;
            }
        }
        false
    }))
}

fn sanitize_metadata(value: Option<&str>, work: &OperationWorkMeter) -> Result<Option<String>> {
    let Some(value) = value.filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    work.charge_emit_work(1 + value.len().div_ceil(32))?;
    let decoded = decode_mermaid_entities_for_render_text(value);
    work.charge_emit_work(decoded.len().div_ceil(32))?;
    let filtered: String = decoded.chars().filter(|&ch| is_xml_1_0_char(ch)).collect();
    Ok((!filtered.is_empty()).then_some(filtered))
}

// Parity's escape_xml decodes Mermaid entities before writing XML. Keep only changed strings
// alive for the borrowed scene, while measuring the same source labels as the SVG writer.
fn decode_labels<'a>(
    layout: &'a GitGraphDiagramLayout,
    title: Option<&'a str>,
    work: &OperationWorkMeter,
) -> Result<HashMap<&'a str, String>> {
    let mut decoded = HashMap::new();
    let mut retain = |text: &'a str| -> Result<()> {
        work.charge_emit_work(1 + text.len().div_ceil(32))?;
        let content = decode_mermaid_entities_for_render_text(text);
        if content != text {
            work.charge_emit_work(content.len().div_ceil(32))?;
            decoded.insert(text, content.into_owned());
        }
        Ok(())
    };
    if let Some(text) = title {
        retain(text)?;
    }
    if layout.show_branches {
        for branch in &layout.branches {
            work.charge_emit_work(1 + branch.name.len().div_ceil(32))?;
            for row in gitgraph_branch_label_rows(&branch.name) {
                retain(row)?;
            }
        }
    }
    for commit in &layout.commits {
        work.charge_emit_work(1 + commit.id.len().div_ceil(32))?;
        if gitgraph_commit_label_is_visible(layout, commit) {
            retain(&commit.id)?;
        }
        for tag in &commit.tags {
            retain(tag)?;
        }
    }
    Ok(decoded)
}

fn decoded_text<'a>(decoded: &'a HashMap<&str, String>, text: &'a str) -> &'a str {
    decoded.get(text).map_or(text, String::as_str)
}

fn check_text(text: &str, work: &OperationWorkMeter) -> Result<()> {
    work.charge_emit_work(1 + text.len().div_ceil(32))?;
    let mut after_space = true;
    for (index, ch) in text.chars().enumerate() {
        if index.is_multiple_of(1024) {
            work.checkpoint(OperationPhase::Emit)?;
        }
        if (ch == ' ' && after_space) || ch < ' ' || !is_xml_1_0_char(ch) {
            return Err(unsupported(
                "GitGraph text requires SVG whitespace normalization",
            ));
        }
        after_space = ch == ' ';
    }
    if after_space && !text.is_empty() {
        return Err(unsupported(
            "GitGraph text requires SVG whitespace normalization",
        ));
    }
    Ok(())
}

fn route_commands(path: &str, work: &OperationWorkMeter) -> Result<Vec<ScenePathCommand>> {
    // GitGraph layout writes absolute M/L/A commands with explicit separators.
    work.charge_emit_work(1 + path.len().div_ceil(32))?;
    let mut tokens = path
        .split(|ch: char| ch == ',' || ch.is_ascii_whitespace())
        .filter(|token| !token.is_empty());
    let invalid = || unsupported("GitGraph arrow path");
    fn number(token: Option<&str>) -> Option<f64> {
        token?
            .parse::<f64>()
            .ok()
            .filter(|value| (*value as f32).is_finite())
    }
    let point = |tokens: &mut dyn Iterator<Item = &str>| -> Option<[f64; 2]> {
        Some([number(tokens.next())?, number(tokens.next())?])
    };
    let flag = |token| match token {
        Some("0") => Ok(false),
        Some("1") => Ok(true),
        _ => Err(invalid()),
    };
    if tokens.next() != Some("M") {
        return Err(invalid());
    }
    let mut commands = vec![ScenePathCommand::MoveTo(
        point(&mut tokens).ok_or_else(invalid)?,
    )];
    while let Some(command) = tokens.next() {
        work.charge_emit_work(1)?;
        commands.push(match command {
            "L" => ScenePathCommand::LineTo(point(&mut tokens).ok_or_else(invalid)?),
            "A" => {
                let radii = point(&mut tokens)
                    .filter(|radii| radii.iter().all(|radius| *radius >= 0.0))
                    .ok_or_else(invalid)?;
                ScenePathCommand::ArcTo {
                    radii,
                    x_axis_rotation_deg: number(tokens.next()).ok_or_else(invalid)?,
                    large_arc: flag(tokens.next())?,
                    clockwise: flag(tokens.next())?,
                    end: point(&mut tokens).ok_or_else(invalid)?,
                }
            }
            _ => return Err(invalid()),
        });
    }
    if commands.len() < 2 {
        return Err(invalid());
    }
    Ok(commands)
}
