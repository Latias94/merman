use merman_model::OperationPhase;
use merman_render_core::{
    Error, Result,
    number_format::canonicalize_number,
    paint_scene::{positioned::*, *},
    resources::OperationWorkMeter,
    root_svg::RootViewportContext,
    text::TextMeasurer,
};

use super::{InfoAppearance, InfoDiagramLayout};

/// Projects the prepared Info version banner directly into native paint.
pub fn with_info_compact_scene<T>(
    layout: &InfoDiagramLayout,
    appearance: &InfoAppearance,
    measurer: &dyn TextMeasurer,
    root_viewport: &RootViewportContext<'_>,
    canvas: Option<SceneColor>,
    work_meter: &OperationWorkMeter,
    visit: impl FnOnce(&PaintScene<'_>) -> Result<T>,
) -> Result<T> {
    work_meter.checkpoint(OperationPhase::Emit)?;

    let bounds = layout.bounds.as_ref().ok_or_else(|| Error::InvalidModel {
        message: "Info layout is missing its prepared viewport bounds".to_owned(),
    })?;
    let bounds = rect(
        bounds.min_x,
        bounds.min_y,
        bounds.max_x - bounds.min_x,
        bounds.max_y - bounds.min_y,
    )?;
    if canonicalize_number(bounds.width()) <= 0.0 || canonicalize_number(bounds.height()) <= 0.0 {
        return Err(unsupported("info viewport has zero size"));
    }
    let scene_viewport = viewport(bounds, root_viewport, canvas)?;

    let (family, fill_color, version) = match appearance {
        InfoAppearance::Mermaid(style) => {
            let text_color = style.css.text_color();
            let resolved = if text_color.trim().is_empty() {
                ink("#333333")?
            } else {
                ink(text_color)?
            };
            (style.css.font_family(), resolved, &style.version)
        }
        InfoAppearance::Native(style) => {
            let [red, green, blue, alpha] = style.text_color.channels();
            (
                style.font_family.as_str(),
                SceneColor {
                    red: f64::from(red),
                    green: f64::from(green),
                    blue: f64::from(blue),
                    alpha: f64::from(alpha) / 255.0,
                },
                &style.version,
            )
        }
    };

    let text_style = LabelStyle {
        family,
        size: version.font_size_px,
        weight: None,
        fill: fill_color,
    };
    let mut groups = Vec::new();
    if let Some(version_label) = label(
        &layout.version,
        Point::new(version.x, version.y),
        SceneTextAnchor::Middle,
        LabelBaseline::Alphabetic,
        text_style,
        measurer,
    )? {
        let mut group = PositionedGroup::new("version", SceneRole::Annotation);
        group.push_label(version_label);
        groups.push(group);
    }

    with_scene(
        &groups,
        scene_viewport,
        SceneMetadata::default(),
        work_meter,
        visit,
    )
}
