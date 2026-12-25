//! Typed compact Sequence preparation and scene projection.

use std::sync::Arc;

use merman_model::{
    OperationPhase,
    families::sequence::SequenceDiagramModel,
    family::DiagramFamilyId,
    presentation::{PresentationConfig, PresentationMetadata},
    source::SourceCapability,
};
use merman_render_core::{
    Error, Result,
    math::NativeMathFallbackPolicy,
    paint_scene::{PaintScene, SceneEdgeLayers},
    resources::OperationWorkMeter,
    root_svg::RootViewportContext,
    svg_css::SvgId,
    svg_output::SvgOutputProfile,
    text::{TextMeasurer, parse_plain_font_stack},
};
use merman_theme_contract::v2::Color;

use crate::{
    preparation::{prepare_sequence_diagram_with_math_policy, sequence_render_title},
    svg::{
        SequenceSvgRequest,
        compact::{self, SequenceCompactError, SequenceCompactPolicy},
    },
};

/// Prepares and visits the existing compact Sequence scene with operation-owned measurement
/// and resource services. The lean entry point uses intrinsic layout and classic typography.
#[allow(clippy::too_many_arguments)]
pub fn with_compact_scene<T>(
    model: &SequenceDiagramModel,
    metadata: &PresentationMetadata,
    layout_measurer: &dyn TextMeasurer,
    emit_measurer: &dyn TextMeasurer,
    id: SvgId<'_>,
    meter: &Arc<OperationWorkMeter>,
    canvas: Option<Color>,
    trusted_theme_css: bool,
    visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgId<'_>) -> Result<T>,
) -> Result<T> {
    meter.checkpoint(OperationPhase::Layout)?;
    admit_plain_config(&metadata.effective_config, trusted_theme_css, meter)?;
    admit_plain_model(model, metadata.title.as_deref(), meter)?;
    let fallback = NativeMathFallbackPolicy::Strict;
    let prepared = prepare_sequence_diagram_with_math_policy(
        model,
        metadata.title.as_deref(),
        &metadata.effective_config,
        None,
        layout_measurer,
        (None, Some(fallback)),
        Arc::clone(meter),
    )?;
    let request = SequenceSvgRequest {
        prepared: &prepared,
        semantic: model,
        config: &metadata.effective_config,
        measurer: emit_measurer,
        diagram_id: id,
        viewport: RootViewportContext::new(DiagramFamilyId::SEQUENCE, id),
        work_meter: meter,
        canvas_background: canvas,
    };
    let policy = SequenceCompactPolicy {
        canvas: None,
        textures: &[],
        allows_trusted_theme_css: trusted_theme_css,
        theme_css_admitted: true,
        math_fallback: fallback,
    };
    compact::with_compact_scene(&request, policy, visit).map_err(|error| match error {
        SequenceCompactError::Render(error) => error,
        SequenceCompactError::Unsupported(reason) => unsupported(reason),
    })
}

fn unsupported(reason: &'static str) -> Error {
    Error::UnsupportedSvgOutputProfile {
        profile: SvgOutputProfile::NativeCompact,
        reason,
    }
}

fn admit_plain_config(
    config: &PresentationConfig,
    trusted_theme_css: bool,
    meter: &OperationWorkMeter,
) -> Result<()> {
    merman_render_core::config::admit_compact_theme_css(
        config,
        trusted_theme_css,
        meter,
        SourceCapability::CssStyles.id(),
    )?;
    if config.explicit_config_owns_path("htmlLabels") && config.get_bool("htmlLabels") == Some(true)
    {
        return Err(unsupported(SourceCapability::RichHtml.id()));
    }
    for path in [
        "fontFamily",
        "themeVariables.fontFamily",
        "sequence.actorFontFamily",
        "sequence.messageFontFamily",
        "sequence.noteFontFamily",
    ] {
        if let Some(family) = config.get_str(path) {
            meter.charge(1 + family.len().div_ceil(32))?;
            let family = family.trim().trim_end_matches(';');
            if !family.is_empty() && parse_plain_font_stack(family).is_none() {
                return Err(unsupported("font-family"));
            }
        }
    }
    Ok(())
}

fn admit_plain_model(
    model: &SequenceDiagramModel,
    title: Option<&str>,
    meter: &OperationWorkMeter,
) -> Result<()> {
    let title = sequence_render_title(model.title.as_deref(), title);
    for label in title
        .into_iter()
        .chain(model.acc_title.as_deref())
        .chain(model.acc_descr.as_deref())
        .chain(model.messages.iter().map(|message| message.message_text()))
    {
        admit_plain_label(label, meter)?;
    }
    for actor in model.actors.values() {
        if !actor.links.is_empty() {
            meter.checkpoint(OperationPhase::Layout)?;
            return Err(unsupported(SourceCapability::Links.id()));
        }
        admit_plain_label(&actor.description, meter)?;
    }
    Ok(())
}

fn admit_plain_label(label: &str, meter: &OperationWorkMeter) -> Result<()> {
    meter.charge(1 + label.len().div_ceil(32))?;
    merman_markup::plain::validate_label_controlled(label, meter.control())?
        .map_err(|capability| unsupported(capability.id()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_core::{MermaidEngine, ParseOptions};
    use merman_model::presentation::RenderSemanticModel;
    use merman_render_core::{resources::RenderResourcePolicy, text::DeterministicTextMeasurer};

    #[test]
    fn typed_input_requires_html_and_link_admission_before_visiting_a_scene() {
        let parsed = MermaidEngine::new()
            .parse_diagram_for_render_model_sync(
                "sequenceDiagram\nAlice->>Bob: Hi",
                ParseOptions::strict(),
            )
            .unwrap()
            .unwrap()
            .into_presentation();
        let RenderSemanticModel::Sequence(model) = parsed.model() else {
            panic!("expected a Sequence model");
        };
        let mut model = model.clone();
        let measurer = DeterministicTextMeasurer::default();
        let id = SvgId::new("typed-sequence").unwrap();
        let render = |model: &SequenceDiagramModel| {
            let meter = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::interactive()));
            with_compact_scene(
                model,
                parsed.metadata(),
                &measurer,
                &measurer,
                id,
                &meter,
                None,
                false,
                |_, _, _| -> Result<()> { panic!("unsupported input must not visit a scene") },
            )
        };

        let alice = model.actors.get_mut("Alice").unwrap();
        alice.description = "<b>Alice</b>".into();
        assert!(matches!(
            render(&model),
            Err(Error::UnsupportedSvgOutputProfile {
                profile: SvgOutputProfile::NativeCompact,
                reason: "rich-html",
            })
        ));

        let alice = model.actors.get_mut("Alice").unwrap();
        alice.description = "Alice".into();
        alice
            .links
            .insert("Docs".into(), "https://example.test/".into());
        assert!(matches!(
            render(&model),
            Err(Error::UnsupportedSvgOutputProfile {
                profile: SvgOutputProfile::NativeCompact,
                reason: "links",
            })
        ));
    }
}
