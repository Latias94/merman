use std::borrow::Cow;

use merman_model::{OperationPhase, text::is_xml_1_0_char};
use merman_render_core::{
    Result,
    entities::decode_mermaid_entities_for_render_text,
    mermaid_style::{
        ParsedStyleDeclaration, parse_css_absolute_length_px, parse_style_declaration,
        visit_style_declaration_boundaries_with_checkpoints,
    },
    paint_scene::{positioned::*, *},
    resources::OperationWorkMeter,
    root_svg::{DiagramBounds, RootViewportContext, RootViewportSpec},
    text::{FontStyle, TextMeasurer, TextStyle, resolve_css_font_weight},
};

use super::{
    TREEMAP_SECTION_INNER_PADDING_PX, TreemapDiagramLayout, TreemapStyle, format_treemap_value,
    svg::{
        leaf_clip_size,
        render::{
            SECTION_LABEL_INSET_X, TreemapLeafTypography, TreemapSectionHeader, TreemapTextMeasure,
        },
    },
    treemap_view_box,
};

/// Projects the prepared Treemap with the viewport and text fitting used by its Parity SVG.
#[allow(clippy::too_many_arguments)]
pub fn with_treemap_compact_scene<T>(
    layout: &TreemapDiagramLayout,
    style: &TreemapStyle,
    bbox_measurer: &dyn TextMeasurer,
    computed_length_measurer: &dyn TextMeasurer,
    root_viewport: &RootViewportContext<'_>,
    canvas: Option<SceneColor>,
    work_meter: &OperationWorkMeter,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    work_meter.checkpoint(OperationPhase::Emit)?;
    if let Some(reason) = style.compact_unsupported {
        return Err(unsupported(reason));
    }
    work_meter.charge_emit_work(layout.sections.len().saturating_add(layout.leaves.len()))?;
    if ![layout.width, layout.title_height, layout.diagram_padding]
        .into_iter()
        .all(|number| svg_number(number) && number >= 0.0)
    {
        return Err(unsupported("Treemap viewport geometry"));
    }
    let measure = TreemapTextMeasure {
        measurer: computed_length_measurer,
        work_meter,
        phase: OperationPhase::Emit,
    };
    let bbox = TreemapTextMeasure {
        measurer: bbox_measurer,
        ..measure
    };
    let (title, title_bbox) = if let Some(title) = layout.title.as_deref() {
        work_meter.charge_emit_work(title.len().div_ceil(32))?;
        if title.trim().is_empty() {
            (None, None)
        } else {
            let decoded_title = decode_and_check_text(title, work_meter)?;
            if !style.title_font_size_px.is_some_and(svg_number) {
                return Err(unsupported("Treemap title font size"));
            }
            let font = style.title_text_style();
            let title_bbox = bbox.title_bbox(title, &font)?;
            let label = CompactLabel {
                text: decoded_title,
                at: Point::new(layout.width / 2.0, layout.title_height / 2.0),
                anchor: SceneTextAnchor::Middle,
                baseline: LabelBaseline::Middle,
                font: CompactLabelFont::from_style(style.root_font_family_css(), &font)?,
                fill: &style.css_binding().title_color,
            };
            (Some(label), Some(title_bbox))
        }
    } else {
        (None, None)
    };

    let (min_x, min_y, width, height) = treemap_view_box(layout, title_bbox);
    let view_box = root_viewport
        .plan(RootViewportSpec::mermaid(
            DiagramBounds::from_view_box(min_x, min_y, width, height),
            layout.use_max_width,
        ))
        .map_err(|_| unsupported("Treemap viewport geometry"))?
        .view_box()
        .ok_or_else(|| unsupported("Treemap scene requires a viewBox"))?;
    let view = rect(
        view_box.min_x,
        view_box.min_y,
        view_box.width,
        view_box.height,
    )?;
    if non_zero_clip(view).is_none() || ![view.x1, view.y1].into_iter().all(svg_number) {
        return Err(unsupported("Treemap viewport geometry"));
    }
    let viewport = SceneViewport {
        view_box: SceneBox {
            x: view_box.min_x,
            y: view_box.min_y,
            width: view_box.width,
            height: view_box.height,
        },
        width: view_box.width,
        height: view_box.height,
        canvas: canvas.map(checked_color).transpose()?,
    };

    let mut sections = Vec::new();
    for (index, section) in layout.sections.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        check_node_style(
            section.class_selector.as_deref(),
            section.css_compiled_styles.as_deref(),
            work_meter,
        )?;
        if section.depth == 0 {
            continue;
        }
        let cell = CellGeometry::new(
            section.x0,
            section.y0,
            section.x1,
            section.y1,
            layout.title_height,
        )?;
        let (width, height) = (cell.bounds.width(), cell.bounds.height());
        let visual = style
            .section_visual(index)
            .ok_or_else(|| unsupported("unpaired Treemap section visual"))?;
        let paint = node_paint(
            &visual.fill,
            &visual.stroke,
            &visual.rect_style,
            2.0,
            0.6,
            0.4,
            work_meter,
        )?;
        if style.section_font_size_depends_on_root(index) {
            return Err(unsupported("Treemap root-relative font size"));
        }
        let header = TreemapSectionHeader::new(width, height, style);
        let clip = cell.visible_clip(
            rect(
                header.clip_x().unwrap_or(0.0),
                0.0,
                header.clip_width(),
                header.height,
            )?,
            view,
        );
        let center_y = header.height / 2.0;
        let _ = decode_and_check_text(&section.name, work_meter)?;
        if layout.show_values && section.value != 0.0 {
            work_meter.charge_emit_work(1 + layout.value_format.len().div_ceil(32))?;
        }
        let text = header.text(index, section, layout, style, measure)?;
        let section_family = style.section_font_family_css(index);
        let label = text
            .label
            .filter(|_| clip.is_some())
            .map(|label| -> Result<CompactLabel<'_>> {
                Ok(CompactLabel {
                    text: Cow::Owned(decode_and_check_text(&label, work_meter)?.into_owned()),
                    at: Point::new(SECTION_LABEL_INSET_X, center_y),
                    anchor: SceneTextAnchor::Start,
                    baseline: LabelBaseline::Middle,
                    font: CompactLabelFont::from_style(section_family, text.label_style.style())?,
                    fill: &visual.label_fill,
                })
            })
            .transpose()?;
        let value = (!text.hide_value && !text.value.is_empty())
            .then(|| -> Result<CompactLabel<'_>> {
                Ok(CompactLabel {
                    text: Cow::Owned(decode_and_check_text(&text.value, work_meter)?.into_owned()),
                    at: Point::new(width - TREEMAP_SECTION_INNER_PADDING_PX, center_y),
                    anchor: SceneTextAnchor::End,
                    baseline: LabelBaseline::Middle,
                    font: CompactLabelFont::from_style(section_family, text.value_style.style())?,
                    fill: &visual.value_fill,
                })
            })
            .transpose()?;
        sections.push((
            index,
            CompactCell {
                cell,
                paint,
                radius: 0.0,
                clip,
                label,
                value,
            },
        ));
    }

    let mut leaves = Vec::new();
    let typography = TreemapLeafTypography::new(layout.leaves.len(), style);
    for (index, leaf) in layout.leaves.iter().enumerate() {
        work_meter.charge_emit_work(1)?;
        check_node_style(
            leaf.class_selector.as_deref(),
            leaf.css_compiled_styles.as_deref(),
            work_meter,
        )?;
        if style.leaf_font_size_depends_on_root(index) {
            return Err(unsupported("Treemap root-relative font size"));
        }
        let cell = CellGeometry::new(leaf.x0, leaf.y0, leaf.x1, leaf.y1, layout.title_height)?;
        let (width, height) = (cell.bounds.width(), cell.bounds.height());
        let (clip_width, clip_height) = leaf_clip_size(width, height);
        let clip = cell.visible_clip(rect(0.0, 0.0, clip_width, clip_height)?, view);
        let visual = style
            .leaf_visual(index)
            .ok_or_else(|| unsupported("unpaired Treemap leaf visual"))?;
        if let Some((palette, ordinal)) = style.native_patterns.as_ref().zip(visual.native_category)
            && !(ordinal % palette.fill.len()).is_multiple_of(6)
        {
            return Err(unsupported("native Treemap pattern"));
        }
        let radius = style.native_radius.unwrap_or(0.0);
        if !svg_number(radius) || radius < 0.0 {
            return Err(unsupported("Treemap leaf radius"));
        }
        let fill_opacity = if style.native_radius.is_some() {
            1.0
        } else {
            0.3
        };
        let paint = node_paint(
            &visual.fill,
            &visual.stroke,
            &visual.rect_style,
            3.0,
            fill_opacity,
            1.0,
            work_meter,
        )?;
        let decoded_leaf_name = decode_and_check_text(&leaf.name, work_meter)?;
        let fitted_label =
            typography.fit_label(index, &leaf.name, (width, height), style, measure)?;
        // Always format non-zero leaf values when `showValues` is enabled so invalid
        // `valueFormat` errors match Parity even when the text is hidden or clipped out.
        let formatted_value = if layout.show_values && leaf.value != 0.0 {
            work_meter.charge_emit_work(1 + layout.value_format.len().div_ceil(32))?;
            Some(format_treemap_value(leaf.value, &layout.value_format)?)
        } else {
            None
        };
        let leaf_family = style.leaf_font_family_css(index);
        let value = if clip.is_some()
            && !fitted_label.hidden
            && let Some(value) = formatted_value
        {
            let (fitted, value_y) = typography.fit_value(
                index,
                &value,
                (width, height),
                style,
                &fitted_label,
                measure,
            )?;
            (!fitted.hidden)
                .then(|| -> Result<CompactLabel<'_>> {
                    Ok(CompactLabel {
                        text: Cow::Owned(decode_and_check_text(&value, work_meter)?.into_owned()),
                        at: Point::new(width / 2.0, value_y.unwrap_or(0.0)),
                        anchor: SceneTextAnchor::Middle,
                        baseline: LabelBaseline::Hanging,
                        font: CompactLabelFont::from_style(leaf_family, fitted.style.style())?,
                        fill: if fitted.font_size_mutated {
                            &visual.fitted_value_fill
                        } else {
                            &visual.value_fill
                        },
                    })
                })
                .transpose()?
        } else {
            None
        };
        let label = (clip.is_some() && !fitted_label.hidden && !decoded_leaf_name.is_empty())
            .then(|| -> Result<CompactLabel<'_>> {
                Ok(CompactLabel {
                    text: decoded_leaf_name,
                    at: Point::new(width / 2.0, height / 2.0),
                    anchor: SceneTextAnchor::Middle,
                    baseline: LabelBaseline::Middle,
                    font: CompactLabelFont::from_style(leaf_family, fitted_label.style.style())?,
                    fill: if fitted_label.font_size_mutated {
                        &visual.fitted_label_fill
                    } else {
                        &visual.label_fill
                    },
                })
            })
            .transpose()?;
        leaves.push((
            index,
            CompactCell {
                cell,
                paint,
                radius: radius.min(width.min(height) / 2.0),
                clip,
                label,
                value,
            },
        ));
    }

    let mut groups = Vec::new();
    if let Some(title) = &title {
        let mut group = PositionedGroup::new("title", SceneRole::Annotation);
        title.push(&mut group, bbox)?;
        groups.push(group);
    }
    for (index, section) in &sections {
        work_meter.charge_emit_work(1)?;
        if non_zero_clip(section.cell.bounds).is_some() {
            groups.push(section.body(format!("section-{index}"), SceneRole::Cluster));
        }
        if let Some(label) = &section.label {
            let mut group =
                PositionedGroup::new(format!("section-label-{index}"), SceneRole::Annotation)
                    .with_effects(section.label_effects());
            label.push(&mut group, bbox)?;
            groups.push(group);
        }
        if let Some(value) = &section.value {
            let mut group =
                PositionedGroup::new(format!("section-value-{index}"), SceneRole::Annotation)
                    .with_effects(section.cell.effects(None));
            value.push(&mut group, bbox)?;
            groups.push(group);
        }
    }
    for (index, leaf) in &leaves {
        work_meter.charge_emit_work(1)?;
        if non_zero_clip(leaf.cell.bounds).is_some()
            && non_zero_clip((leaf.cell.bounds + leaf.cell.origin.to_vec2()).intersect(view))
                .is_some()
        {
            groups.push(leaf.body(format!("leaf-{index}"), SceneRole::Node));
        }
        if leaf.label.is_some() || leaf.value.is_some() {
            let mut group =
                PositionedGroup::new(format!("leaf-labels-{index}"), SceneRole::Annotation)
                    .with_effects(leaf.label_effects());
            for label in leaf.label.iter().chain(leaf.value.iter()) {
                label.push(&mut group, bbox)?;
            }
            groups.push(group);
        }
    }

    let acc_title = metadata(layout.acc_title.as_deref(), work_meter)?;
    let acc_descr = metadata(layout.acc_descr.as_deref(), work_meter)?;
    with_scene(
        &groups,
        viewport,
        SceneMetadata {
            title: acc_title.as_deref(),
            description: acc_descr.as_deref(),
        },
        work_meter,
        visit,
    )
}

struct CellGeometry {
    bounds: Rect,
    origin: Point,
}

impl CellGeometry {
    fn new(x0: f64, y0: f64, x1: f64, y1: f64, title_height: f64) -> Result<Self> {
        let origin_y = y0 + title_height;
        let width = x1 - x0;
        let height = y1 - y0;
        if ![x0, y0, x1, y1, width, height, origin_y, y1 + title_height]
            .into_iter()
            .all(svg_number)
        {
            return Err(unsupported("Treemap cell geometry"));
        }
        Ok(Self {
            bounds: rect(0.0, 0.0, width, height)?,
            origin: Point::new(x0, origin_y),
        })
    }

    fn visible_clip(&self, local: Rect, view: Rect) -> Option<SceneBox> {
        let clip = non_zero_clip(local)?;
        non_zero_clip((local + self.origin.to_vec2()).intersect(view))?;
        Some(clip)
    }

    fn effects(&self, clip: Option<SceneBox>) -> SceneGroupEffects {
        SceneGroupEffects {
            transform: Some(SceneGroupTransform {
                columns: [[1.0, 0.0], [0.0, 1.0]],
                translation: [self.origin.x, self.origin.y],
            }),
            clip,
            ..Default::default()
        }
    }
}

struct CompactCell<'a> {
    cell: CellGeometry,
    paint: ScenePaint,
    radius: f64,
    clip: Option<SceneBox>,
    label: Option<CompactLabel<'a>>,
    value: Option<CompactLabel<'a>>,
}

impl CompactCell<'_> {
    fn body(&self, id: String, role: SceneRole) -> PositionedGroup<'_> {
        let mut group = PositionedGroup::new(id, role).with_effects(self.cell.effects(None));
        group.push(SceneItem::Rect(SceneRect {
            bounds: scene_box(self.cell.bounds),
            radius: self.radius,
            paint: self.paint,
        }));
        group
    }

    fn label_effects(&self) -> SceneGroupEffects {
        self.cell.effects(self.clip)
    }
}

#[derive(Clone, Copy)]
struct CompactLabelFont<'a> {
    family: &'a str,
    size: f64,
    weight: Option<u16>,
    style: FontStyle,
}

impl<'a> CompactLabelFont<'a> {
    fn from_style(family: &'a str, style: &TextStyle) -> Result<Self> {
        let weight = style
            .font_weight
            .as_deref()
            .map(|raw| {
                resolve_css_font_weight(raw, 400)
                    .ok_or_else(|| unsupported("unresolved Treemap font weight"))
            })
            .transpose()?;
        let font_style = match style.font_style.as_deref().map(str::trim) {
            None | Some("") => FontStyle::Normal,
            Some(value) if value.eq_ignore_ascii_case("normal") => FontStyle::Normal,
            Some(value) if value.eq_ignore_ascii_case("italic") => FontStyle::Italic,
            Some(value) if value.eq_ignore_ascii_case("oblique") => FontStyle::Oblique,
            Some(_) => return Err(unsupported("unresolved Treemap font style")),
        };
        Ok(Self {
            family,
            size: style.font_size,
            weight,
            style: font_style,
        })
    }
}

struct CompactLabel<'a> {
    text: Cow<'a, str>,
    at: Point,
    anchor: SceneTextAnchor,
    baseline: LabelBaseline,
    font: CompactLabelFont<'a>,
    fill: &'a str,
}

impl CompactLabel<'_> {
    fn push<'a>(
        &'a self,
        group: &mut PositionedGroup<'a>,
        measure: TreemapTextMeasure<'_>,
    ) -> Result<()> {
        check_text(&self.text, measure.work_meter)?;
        if ![self.at.x, self.at.y, self.font.size]
            .into_iter()
            .all(svg_number)
        {
            return Err(unsupported("Treemap text geometry"));
        }
        let style = LabelStyle {
            family: self.font.family,
            size: self.font.size,
            weight: self.font.weight,
            fill: checked_color(ink(self.fill)?)?,
        }
        .with_font_style(self.font.style);
        if let Some(label) = label_styled(
            &self.text,
            self.at,
            self.anchor,
            self.baseline,
            style,
            measure.measurer,
        )? {
            group.push_label(label);
        }
        Ok(())
    }
}

fn decode_and_check_text<'a>(text: &'a str, work: &OperationWorkMeter) -> Result<Cow<'a, str>> {
    work.charge_emit_work(1 + text.len().div_ceil(32))?;
    let decoded = decode_mermaid_entities_for_render_text(text);
    check_text(decoded.as_ref(), work)?;
    Ok(decoded)
}

fn check_text(text: &str, work: &OperationWorkMeter) -> Result<()> {
    work.charge_emit_work(1 + text.len().div_ceil(32))?;
    if text.starts_with(' ')
        || text.ends_with(' ')
        || text.contains("  ")
        || text
            .chars()
            .any(|ch| !is_xml_1_0_char(ch) || matches!(ch, '\t' | '\r' | '\n'))
    {
        return Err(unsupported("Treemap whitespace normalization"));
    }
    Ok(())
}

fn metadata<'a>(value: Option<&'a str>, work: &OperationWorkMeter) -> Result<Option<Cow<'a, str>>> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    work.charge_emit_work(1 + value.len().div_ceil(32))?;
    let decoded = decode_mermaid_entities_for_render_text(value);
    if decoded.chars().all(is_xml_1_0_char) {
        Ok(Some(decoded).filter(|text| !text.is_empty()))
    } else {
        let filtered: String = decoded.chars().filter(|&ch| is_xml_1_0_char(ch)).collect();
        Ok((!filtered.is_empty()).then_some(Cow::Owned(filtered)))
    }
}

fn svg_number(value: f64) -> bool {
    value.abs() <= f64::from(f32::MAX)
}

fn checked_color(color: SceneColor) -> Result<SceneColor> {
    if [color.red, color.green, color.blue]
        .into_iter()
        .all(|value| (0.0..=255.0).contains(&value))
        && (0.0..=1.0).contains(&color.alpha)
    {
        Ok(color)
    } else {
        Err(unsupported("Treemap color channels"))
    }
}

fn check_node_style(
    class: Option<&str>,
    declarations: Option<&[String]>,
    work: &OperationWorkMeter,
) -> Result<()> {
    if let Some(class) = class {
        work.charge_emit_work(1 + class.len().div_ceil(32))?;
        if !class.trim().is_empty() {
            return Err(unsupported("Treemap class style overrides"));
        }
    }
    for list in declarations.unwrap_or_default() {
        visit_declarations(list, work, |declaration| {
            if declaration.important()
                || !matches!(
                    declaration.property(),
                    "fill" | "stroke" | "stroke-width" | "fill-opacity" | "stroke-opacity"
                )
            {
                return Err(unsupported("Treemap node CSS property"));
            }
            Ok(())
        })?;
    }
    Ok(())
}

fn visit_declarations<'a>(
    css: &'a str,
    work: &OperationWorkMeter,
    mut visit: impl FnMut(ParsedStyleDeclaration<'a>) -> Result<()>,
) -> Result<()> {
    work.charge_emit_work(1 + css.len().div_ceil(32))?;
    let mut checkpoint = || -> Result<()> { Ok(work.checkpoint(OperationPhase::Emit)?) };
    visit_style_declaration_boundaries_with_checkpoints(css, &mut checkpoint, |boundary| {
        work.charge_emit_work(1)?;
        if boundary.raw() != ";" {
            visit(
                parse_style_declaration(boundary.raw())
                    .ok_or_else(|| unsupported("Treemap node CSS declaration"))?,
            )?;
        }
        Ok(true)
    })
}

fn node_paint<'a>(
    mut fill_css: &'a str,
    mut stroke_css: &'a str,
    rect_style: &'a str,
    mut width: f64,
    mut fill_opacity: f64,
    mut stroke_opacity: f64,
    work: &OperationWorkMeter,
) -> Result<ScenePaint> {
    visit_declarations(rect_style, work, |decl| {
        match decl.property() {
            "fill" => fill_css = decl.value(),
            "stroke" => stroke_css = decl.value(),
            "stroke-width" => {
                width = parse_css_absolute_length_px(decl.value())
                    .filter(|&width| svg_number(width))
                    .ok_or_else(|| unsupported("Treemap stroke width"))?;
            }
            "fill-opacity" => fill_opacity = css_opacity(&decl)?,
            "stroke-opacity" => stroke_opacity = css_opacity(&decl)?,
            _ => return Err(unsupported("Treemap node CSS property")),
        }
        Ok(())
    })?;
    let fill_with_opacity = |color, opacity| {
        fill(color)?
            .map(|color| opacity_color(checked_color(color)?, opacity))
            .transpose()
    };
    work.charge_emit_work(fill_css.len().div_ceil(32) + stroke_css.len().div_ceil(32))?;
    Ok(ScenePaint {
        fill: fill_with_opacity(fill_css, fill_opacity)?,
        stroke: fill_with_opacity(stroke_css, stroke_opacity)?
            .map(|color| SceneStroke::new(color, width)),
    })
}

fn css_opacity(decl: &ParsedStyleDeclaration<'_>) -> Result<f64> {
    if !decl.is_single_component_value() {
        return Err(unsupported("Treemap paint opacity"));
    }
    let value = decl.value();
    let (number, scale) = value
        .strip_suffix('%')
        .map_or((value, 1.0), |number| (number, 100.0));
    number
        .parse::<f64>()
        .ok()
        .map(|number| number / scale)
        .filter(|opacity| (0.0..=1.0).contains(opacity))
        .ok_or_else(|| unsupported("Treemap paint opacity"))
}

#[cfg(test)]
mod tests;
