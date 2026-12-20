use super::preset::SvgPipelinePreset;
use crate::DiagramFamilyId;
use crate::environment::{RenderSession, RoutedTextMeasurer, TextMeasurementPhase};
use crate::resources::{OperationWorkMeter, ResourceLimitExceeded, ResourceLimitPhase};
use merman_model::OperationPhase;
use merman_render_core::svg_scan::{
    CssXmlLocation, SvgTagScanner, XmlCssSource, checkpoint_loop,
    next_svg_quoted_attr_with_checkpoints, start_tag_name,
};
#[cfg(feature = "svg-inline-contract")]
use merman_render_core::svg_validation::SvgValidation;
use merman_render_core::svg_xml::SVG_NAMESPACE;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SvgPostprocessMetadata {
    family_id: Option<DiagramFamilyId>,
    diagram_type: Option<String>,
    diagram_title: Option<String>,
    svg_id: Option<String>,
}

impl SvgPostprocessMetadata {
    pub fn new() -> Self {
        Self::default()
    }

    /// Recovers descriptive metadata from the root SVG without granting family capabilities.
    ///
    /// Family-specific passes consume an explicitly supplied [`DiagramFamilyId`], never metadata
    /// inferred from SVG text.
    pub fn from_svg(svg: &str) -> Self {
        let mut checkpoint = || Ok::<(), std::convert::Infallible>(());
        match Self::from_svg_with_checkpoints(svg, &mut checkpoint) {
            Ok(metadata) => metadata,
            Err(error) => match error {},
        }
    }

    pub(crate) fn from_svg_with_execution(
        svg: &str,
        execution: SvgPostprocessExecution<'_>,
    ) -> crate::Result<Self> {
        execution.checkpoint()?;
        execution.preflight_svg_byte_count(svg.len())?;
        Self::from_svg_with_checkpoints(svg, &mut || execution.checkpoint())
    }

    fn from_svg_with_checkpoints<E>(
        svg: &str,
        checkpoint: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<Self, E> {
        checkpoint()?;
        let mut scanner = SvgTagScanner::new(svg);
        let mut tag_iteration = 0usize;
        let (root_tag, root_prefix) = loop {
            let Some(tag) = scanner.next_with_checkpoints(checkpoint)? else {
                return Ok(Self::default());
            };
            checkpoint_loop(tag_iteration, checkpoint)?;
            tag_iteration = tag_iteration.saturating_add(1);
            let Some(root_name) = start_tag_name(tag.raw()) else {
                continue;
            };
            let (prefix, local_name) = root_name
                .rsplit_once(':')
                .map_or((None, root_name), |(prefix, name)| (Some(prefix), name));
            if local_name != "svg" {
                return Ok(Self::default());
            }
            break (tag.raw(), prefix);
        };

        let mut is_svg_namespace = root_prefix.is_none();
        let mut diagram_type = None;
        let mut svg_id = None;
        let mut cursor = 0usize;
        let mut attribute_iteration = 0usize;
        while let Some(attribute) =
            next_svg_quoted_attr_with_checkpoints(root_tag, cursor, checkpoint)?
        {
            checkpoint_loop(attribute_iteration, checkpoint)?;
            attribute_iteration = attribute_iteration.saturating_add(1);
            let name = &root_tag[attribute.name_start..attribute.name_end];
            let value = &root_tag[attribute.value_start..attribute.value_end];
            let is_root_binding = match root_prefix {
                Some(prefix) => name.strip_prefix("xmlns:") == Some(prefix),
                None => name == "xmlns",
            };
            if is_root_binding {
                let binding = XmlCssSource::new(value, CssXmlLocation::Attribute, checkpoint)?;
                is_svg_namespace = binding.is_some_and(|binding| {
                    binding.logical() == SVG_NAMESPACE
                        || (root_prefix.is_none() && binding.logical().is_empty())
                });
            } else if name.eq_ignore_ascii_case("aria-roledescription") && diagram_type.is_none() {
                diagram_type = Some(value);
            } else if name.eq_ignore_ascii_case("id") && svg_id.is_none() {
                svg_id = Some(value);
            }
            cursor = attribute.full_end;
        }
        if !is_svg_namespace {
            checkpoint()?;
            return Ok(Self::default());
        }
        let diagram_type = diagram_type
            .map(|value| copy_trimmed_with_checkpoints(value, checkpoint))
            .transpose()?;
        let svg_id = svg_id
            .map(|value| copy_trimmed_with_checkpoints(value, checkpoint))
            .transpose()?;
        checkpoint()?;

        Ok(Self {
            diagram_type,
            svg_id,
            ..Self::default()
        })
    }

    /// Supplies the renderer-owned family identity required by family-specific built-in passes.
    pub(crate) fn with_family_id(mut self, family_id: DiagramFamilyId) -> Self {
        self.family_id = Some(family_id);
        self
    }

    /// Records descriptive diagram metadata without granting family-specific processing.
    pub fn with_diagram_type(mut self, diagram_type: impl Into<String>) -> Self {
        self.diagram_type = Some(diagram_type.into());
        self
    }

    pub fn with_optional_diagram_type(mut self, diagram_type: Option<impl Into<String>>) -> Self {
        self.diagram_type = diagram_type.map(Into::into);
        self
    }

    pub fn with_diagram_title(mut self, diagram_title: impl Into<String>) -> Self {
        self.diagram_title = Some(diagram_title.into());
        self
    }

    pub fn with_optional_diagram_title(mut self, diagram_title: Option<impl Into<String>>) -> Self {
        self.diagram_title = diagram_title.map(Into::into);
        self
    }

    pub fn with_svg_id(mut self, svg_id: impl Into<String>) -> Self {
        self.svg_id = Some(svg_id.into());
        self
    }

    pub fn with_optional_svg_id(mut self, svg_id: Option<impl Into<String>>) -> Self {
        if let Some(svg_id) = svg_id {
            self.svg_id = Some(svg_id.into());
        }
        self
    }

    pub fn diagram_type(&self) -> Option<&str> {
        self.diagram_type.as_deref()
    }

    pub fn family_id(&self) -> Option<DiagramFamilyId> {
        self.family_id
    }

    pub fn diagram_title(&self) -> Option<&str> {
        self.diagram_title.as_deref()
    }

    pub fn svg_id(&self) -> Option<&str> {
        self.svg_id.as_deref()
    }
}

fn copy_trimmed_with_checkpoints<E>(
    value: &str,
    checkpoint: &mut impl FnMut() -> Result<(), E>,
) -> Result<String, E> {
    let value = value.trim();
    checkpoint()?;
    let mut copied = String::with_capacity(value.len());
    for (index, character) in value.chars().enumerate() {
        checkpoint_loop(index, checkpoint)?;
        copied.push(character);
    }
    checkpoint()?;
    Ok(copied)
}

/// Operation-owned capabilities available to built-in SVG postprocessing stages.
///
/// Custom [`super::SvgPostprocessor`] implementations retain the documented opaque-callback
/// boundary. This projection is intentionally crate-private so built-ins can cooperate without
/// exposing the render session or its resource ledger through the public extension API.
#[derive(Clone, Copy)]
pub(crate) struct SvgPostprocessExecution<'a> {
    session: &'a RenderSession,
}

#[cfg_attr(not(feature = "parity-svg"), allow(dead_code))]
impl<'a> SvgPostprocessExecution<'a> {
    pub(crate) const fn new(session: &'a RenderSession) -> Self {
        Self { session }
    }

    pub(crate) fn checkpoint(self) -> crate::Result<()> {
        self.session.checkpoint(OperationPhase::Postprocess)
    }

    pub(crate) fn work_meter(self) -> &'a OperationWorkMeter {
        self.session.work_meter()
    }

    pub(crate) fn preflight_svg_byte_count(self, actual: usize) -> crate::Result<()> {
        self.session
            .work_meter()
            .preflight_svg_byte_count(
                actual,
                ResourceLimitPhase::SvgPostprocess,
                OperationPhase::Postprocess,
            )
            .map_err(Into::into)
    }

    #[cfg(feature = "svg-inline-contract")]
    pub(crate) fn validation(self) -> SvgValidation<'a> {
        SvgValidation::new(self.work_meter())
    }

    pub(crate) fn svg_byte_count_overflow(self) -> crate::Error {
        self.session
            .work_meter()
            .terminate_svg_byte_count_overflow(
                ResourceLimitPhase::SvgPostprocess,
                OperationPhase::Postprocess,
            )
            .into()
    }

    pub(crate) fn terminate_resource_error(self, error: ResourceLimitExceeded) -> crate::Error {
        self.session
            .work_meter()
            .terminate_absolute_resource_error(error, OperationPhase::Postprocess)
            .into()
    }

    pub(crate) fn controlled_text_measurer(
        self,
        phase: TextMeasurementPhase,
    ) -> RoutedTextMeasurer<'a> {
        self.session
            .controlled_text_measurer(phase, OperationPhase::Postprocess)
    }
}

#[derive(Clone, Copy)]
#[cfg_attr(not(feature = "parity-svg"), allow(dead_code))]
pub struct SvgPostprocessContext<'a> {
    preset: SvgPipelinePreset,
    pass_index: usize,
    pass_name: &'a str,
    metadata: &'a SvgPostprocessMetadata,
    session: &'a RenderSession,
    verify_prepared_math: bool,
}

impl std::fmt::Debug for SvgPostprocessContext<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SvgPostprocessContext")
            .field("preset", &self.preset)
            .field("pass_index", &self.pass_index)
            .field("pass_name", &self.pass_name)
            .field("metadata", &self.metadata)
            .finish_non_exhaustive()
    }
}

#[cfg_attr(not(feature = "parity-svg"), allow(dead_code))]
impl<'a> SvgPostprocessContext<'a> {
    pub(crate) fn new(
        preset: SvgPipelinePreset,
        pass_index: usize,
        pass_name: &'a str,
        metadata: &'a SvgPostprocessMetadata,
        session: &'a RenderSession,
    ) -> Self {
        Self {
            preset,
            pass_index,
            pass_name,
            metadata,
            session,
            verify_prepared_math: false,
        }
    }

    pub(super) fn with_prepared_math_preservation(mut self, verify: bool) -> Self {
        self.verify_prepared_math = verify;
        self
    }

    pub(super) fn check_css_override(&self, policy: super::CssOverridePolicy) -> crate::Result<()> {
        if self.verify_prepared_math && policy == super::CssOverridePolicy::StripExistingImportant {
            return Err(crate::Error::svg_postprocess(
                "prepared-math-terminal-receipt",
                "prepared math requires preserving existing CSS priorities",
            ));
        }
        Ok(())
    }

    pub fn preset(&self) -> SvgPipelinePreset {
        self.preset
    }

    pub fn pass_index(&self) -> usize {
        self.pass_index
    }

    pub fn pass_name(&self) -> &'a str {
        self.pass_name
    }

    pub fn diagram_type(&self) -> Option<&'a str> {
        self.metadata.diagram_type()
    }

    pub fn family_id(&self) -> Option<DiagramFamilyId> {
        self.metadata.family_id()
    }

    pub fn diagram_title(&self) -> Option<&'a str> {
        self.metadata.diagram_title()
    }

    pub fn svg_id(&self) -> Option<&'a str> {
        self.metadata.svg_id()
    }

    pub fn text_measurer(&self, phase: TextMeasurementPhase) -> RoutedTextMeasurer<'a> {
        self.session.text_measurer(phase)
    }

    pub(crate) fn controlled_text_measurer(
        &self,
        phase: TextMeasurementPhase,
    ) -> RoutedTextMeasurer<'a> {
        self.session
            .controlled_text_measurer(phase, OperationPhase::Postprocess)
    }

    /// Checks the operation-owned postprocess control for work performed by a built-in pass.
    pub(crate) fn checkpoint(&self) -> crate::Result<()> {
        self.execution().checkpoint()
    }

    pub(crate) const fn execution(&self) -> SvgPostprocessExecution<'a> {
        SvgPostprocessExecution::new(self.session)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "parity-svg")]
    use crate::environment::RenderEnvironment;
    #[cfg(feature = "parity-svg")]
    use crate::svg::pipeline::{ScopedCssPostprocessor, SvgPipeline};

    #[test]
    fn metadata_extracts_root_svg_id_and_diagram_type() {
        let metadata = SvgPostprocessMetadata::from_svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg" id="diagram-1" aria-roledescription="quadrantChart"><g/></svg>"#,
        );

        assert_eq!(metadata.svg_id(), Some("diagram-1"));
        assert_eq!(metadata.diagram_type(), Some("quadrantChart"));
        assert_eq!(metadata.family_id(), None);
    }

    #[test]
    #[cfg(feature = "parity-svg")]
    fn metadata_scopes_css_using_the_qualified_root_id() {
        let root = concat!(
            r#"<s:svg xmlns:s="http://www.w3.org/2000/svg" xmlns:t="http://www.w3.org/2000/svg" "#,
            r#"id="7&amp;notes" aria-roledescription="quadrantChart">"#,
        );
        let svg = format!("{root}<t:style>.base{{fill:blue;}}</t:style><s:g/></s:svg>");
        let metadata = SvgPostprocessMetadata::from_svg(&svg);
        assert_eq!(metadata.svg_id(), Some("7&amp;notes"));
        assert_eq!(metadata.diagram_type(), Some("quadrantChart"));
        assert_eq!(metadata.family_id(), None);

        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let output = SvgPipeline::parity()
            .with_postprocessor(
                ScopedCssPostprocessor::new(".node { fill: green; }").with_existing_style_merge(),
            )
            .process_to_string(&svg, &session)
            .unwrap();
        assert_eq!(
            output,
            format!(
                r"{root}<t:style>.base{{fill:blue;}}#\37 \26 notes .node {{ fill: green; }}</t:style><s:g/></s:svg>"
            ),
        );
    }

    #[test]
    fn metadata_ignores_svg_local_names_in_other_namespaces() {
        for svg in [
            r#"<figure:svg xmlns:figure="urn:notes" xmlns="http://www.w3.org/2000/svg" id="other" aria-roledescription="figure"/>"#,
            r#"<svg xmlns="urn:notes" id="other" aria-roledescription="figure"/>"#,
        ] {
            assert_eq!(
                SvgPostprocessMetadata::from_svg(svg),
                SvgPostprocessMetadata::default()
            );
        }
    }

    #[test]
    fn metadata_ignores_non_root_ids() {
        let metadata = SvgPostprocessMetadata::from_svg(
            r#"<g id="nested" aria-roledescription="quadrantChart"></g>"#,
        );

        assert_eq!(metadata.svg_id(), None);
        assert_eq!(metadata.diagram_type(), None);
        assert_eq!(metadata.family_id(), None);
    }

    #[test]
    fn metadata_rejects_comment_spoofs_and_nested_svg_roles() {
        for svg in [
            r#"<!-- <svg id="spoof" aria-roledescription="quadrantChart"> --><g/>"#,
            r#"<g><svg id="nested" aria-roledescription="quadrantChart"/></g>"#,
        ] {
            let metadata = SvgPostprocessMetadata::from_svg(svg);

            assert_eq!(metadata.svg_id(), None, "{svg}");
            assert_eq!(metadata.diagram_type(), None, "{svg}");
            assert_eq!(metadata.family_id(), None, "{svg}");
        }
    }

    #[test]
    fn metadata_accepts_a_root_svg_after_xml_prolog_and_comment() {
        let metadata = SvgPostprocessMetadata::from_svg(
            r#"<?xml version="1.0"?><!-- generated --><svg id="root" aria-roledescription="quadrantChart"/>"#,
        );

        assert_eq!(metadata.svg_id(), Some("root"));
        assert_eq!(metadata.diagram_type(), Some("quadrantChart"));
        assert_eq!(metadata.family_id(), None);
    }

    #[test]
    fn diagram_type_string_does_not_forge_typed_family_context() {
        let metadata = SvgPostprocessMetadata::new().with_diagram_type("quadrantChart");

        assert_eq!(metadata.diagram_type(), Some("quadrantChart"));
        assert_eq!(metadata.family_id(), None);
    }
}
