//! Bounded preparation and serialization of SVG with glyph outlines.

use std::fmt::Write as _;

use crate::direct::{ExportInput, PaintCallback};
use crate::{DirectPaintScene, ExportTreeSource};
use merman_model::OperationControl;
use merman_render::svg::ResvgCompatibleSvg;

use crate::conversion::{plan_embedded_images_with_presence, validate_embedded_image_limit};
use crate::operation::{
    MAX_ENCODED_OUTPUT_BYTES_RESOURCE_LIMIT_ID, check_encoded_output_len, export_checkpoint,
    run_recursive_svg_backend,
};
use crate::viewport::svg_usvg_limits;
use crate::{
    EmbeddedImageLimit, EmbeddedImagePlan, ExportError, ExportFontPlan, ExportRgbaColor,
    ParsedExportSvg, Result, SvgConversionLimits, SvgConversionPlan, SvgExportFonts,
};
#[cfg(feature = "native-fonts")]
use crate::{NativeFontContext, NativeFontError};

/// Serialization, font, and resource policy for outlined SVG.
#[derive(Debug, Clone, PartialEq)]
pub struct OutlinedSvgOptions {
    /// Optional CSS solid color painted behind the SVG content.
    pub matte: Option<String>,
    /// Decimal precision (`0..=12`) for serialized path and geometry coordinates.
    pub coordinates_precision: u8,
    /// Decimal precision (`0..=12`) for serialized SVG transform matrices.
    pub transforms_precision: u8,
    /// Resource limits for embedded raster images inside the SVG.
    pub embedded_image_limit: EmbeddedImageLimit,
    /// Structural limits checked on the parsed `usvg` tree before glyph outlining.
    pub conversion_limits: SvgConversionLimits,
    /// Optional reusable native font context for glyph outlining.
    #[cfg(feature = "native-fonts")]
    pub font_context: Option<NativeFontContext>,
}

impl Default for OutlinedSvgOptions {
    fn default() -> Self {
        Self {
            matte: None,
            coordinates_precision: 2,
            transforms_precision: 4,
            embedded_image_limit: EmbeddedImageLimit::default(),
            conversion_limits: SvgConversionLimits::default(),
            #[cfg(feature = "native-fonts")]
            font_context: None,
        }
    }
}

impl OutlinedSvgOptions {
    /// Attaches a reusable [`NativeFontContext`] for resolving text glyphs to paths.
    #[cfg(feature = "native-fonts")]
    pub fn with_font_context(mut self, font_context: NativeFontContext) -> Self {
        self.font_context = Some(font_context);
        self
    }
}

/// Font resolution and conversion evidence frozen before serialization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutlinedSvgExportReport {
    /// Source used to construct the export tree.
    pub tree_source: ExportTreeSource,
    /// Font sources consulted and selected during glyph outlining.
    pub fonts: ExportFontPlan,
    /// Structural SVG conversion counts recorded on the parsed tree.
    pub conversion: SvgConversionPlan,
    /// Embedded raster image counts and byte/pixel totals admitted for export.
    pub embedded_images: EmbeddedImagePlan,
    /// Whether converted HTML label styles retain native CSS fallback residuals.
    pub fallback_css_residual: bool,
}

/// Validated and parsed input for the outlined SVG serializer.
pub struct PreparedOutlinedSvg {
    tree: usvg::Tree,
    write_options: usvg::WriteOptions,
    root_options: usvg::SvgRootOptions,
    matte: Option<ExportRgbaColor>,
    title: Option<String>,
    desc: Option<String>,
    report: OutlinedSvgExportReport,
    control: OperationControl,
    encoded_output_limit: Option<u64>,
    #[cfg(feature = "native-fonts")]
    font_context: Option<NativeFontContext>,
}

impl PreparedOutlinedSvg {
    /// Tightens the byte ceiling used during serialization.
    pub fn with_encoded_output_limit(mut self, max_bytes: Option<u64>) -> Self {
        self.encoded_output_limit = self.encoded_output_limit.into_iter().chain(max_bytes).min();
        self
    }

    /// Returns the frozen font, conversion, and embedded-image evidence for this export.
    pub const fn report(&self) -> OutlinedSvgExportReport {
        self.report
    }

    /// Serializes the outlined SVG tree to a UTF-8 string.
    ///
    /// # Errors
    ///
    /// Returns [`ExportError`] if serialization exceeds the configured byte limit, is cancelled,
    /// or observes a sticky font-context error.
    pub fn encode(self) -> Result<String> {
        self.encode_with_report().map(|(svg, _)| svg)
    }

    /// Serializes the outlined SVG tree and returns both the SVG string and its frozen report.
    ///
    /// # Errors
    ///
    /// Returns [`ExportError`] if serialization exceeds the configured byte limit, is cancelled,
    /// or observes a sticky font-context error.
    pub fn encode_with_report(self) -> Result<(String, OutlinedSvgExportReport)> {
        let control = self.control.clone();
        run_recursive_svg_backend(&control, move |control| {
            export_checkpoint(control)?;
            let mut root_children = String::new();
            for (tag, text) in [("title", self.title), ("desc", self.desc)] {
                export_checkpoint(control)?;
                if let Some(text) = text {
                    let sanitized: String = text
                        .chars()
                        .filter(|&ch| merman_model::text::is_xml_1_0_char(ch))
                        .collect();
                    let escaped = quick_xml::escape::escape(&sanitized);
                    let additional = tag.len() * 2 + 5 + escaped.len();
                    check_encoded_output_len(
                        (root_children.len() as u64).saturating_add(additional as u64),
                        self.encoded_output_limit,
                    )?;
                    let _ = write!(root_children, "<{tag}>{escaped}</{tag}>");
                }
            }
            if let Some(matte) = self.matte.filter(|color| color.alpha() != 0) {
                export_checkpoint(control)?;
                let rect = format!(
                    r##"<rect width="{}" height="{}" fill="#{:02x}{:02x}{:02x}" fill-opacity="{}"/>"##,
                    self.tree.size().width(),
                    self.tree.size().height(),
                    matte.red(),
                    matte.green(),
                    matte.blue(),
                    f64::from(matte.alpha()) / 255.0,
                );
                check_encoded_output_len(
                    (root_children.len() as u64).saturating_add(rect.len() as u64),
                    self.encoded_output_limit,
                )?;
                root_children.push_str(&rect);
            }

            let svg = self
                .tree
                .try_to_string_with_root(
                    &self.write_options,
                    &self.root_options,
                    &root_children,
                    self.encoded_output_limit,
                    || export_checkpoint(control),
                )
                .map_err(|err| match err {
                    usvg::WriteError::OutputLimitExceeded { actual, max } => {
                        ExportError::ResourceLimitTerminal {
                            limit_id: MAX_ENCODED_OUTPUT_BYTES_RESOURCE_LIMIT_ID,
                            phase: "encoded_output",
                            actual,
                            max,
                        }
                    }
                    usvg::WriteError::Aborted(err) => err,
                })?;
            export_checkpoint(control)?;
            check_encoded_output_len(svg.len() as u64, self.encoded_output_limit)?;
            #[cfg(feature = "native-fonts")]
            if let Some(context) = &self.font_context {
                context.check()?;
            }
            Ok((svg, self.report))
        })
    }
}

/// Prepares a sealed SVG for serialization using the retained or explicit font policy.
pub fn prepare_outlined_svg_controlled(
    svg: &ResvgCompatibleSvg,
    options: &OutlinedSvgOptions,
    control: OperationControl,
) -> Result<PreparedOutlinedSvg> {
    prepare_outlined_svg_with_output_limit_controlled(svg, options, None, control)
}

/// Prepares outlined SVG with a byte ceiling available before glyph expansion starts.
pub fn prepare_outlined_svg_with_output_limit_controlled(
    svg: &ResvgCompatibleSvg,
    options: &OutlinedSvgOptions,
    max_bytes: Option<u64>,
    control: OperationControl,
) -> Result<PreparedOutlinedSvg> {
    let fonts = SvgExportFonts::from_options(
        svg,
        #[cfg(feature = "native-fonts")]
        options.font_context.as_ref(),
    );
    prepare_with_fonts(ExportInput::Svg(svg), options, max_bytes, control, fonts)
}

/// Prepares a sealed SVG using a deferred font policy driven by actual text demand.
#[cfg(feature = "native-fonts")]
pub fn prepare_outlined_svg_with_font_loader_controlled(
    svg: &ResvgCompatibleSvg,
    options: &OutlinedSvgOptions,
    control: OperationControl,
    load: impl FnOnce(
        bool,
        &OperationControl,
    ) -> std::result::Result<Option<NativeFontContext>, NativeFontError>
    + Send,
) -> Result<PreparedOutlinedSvg> {
    prepare_with_fonts(
        ExportInput::Svg(svg),
        options,
        None,
        control,
        SvgExportFonts::Deferred(Box::new(load)),
    )
}

/// Prepares outlined svg export directly from admitted compact paint.
pub fn prepare_direct_outlined_svg_controlled<'a>(
    scene: &'a DirectPaintScene<'a>,
    options: &OutlinedSvgOptions,
    max_bytes: Option<u64>,
    control: OperationControl,
    paint: impl FnOnce(
        &mut usvg::merman_builder::Builder<'_>,
    ) -> std::result::Result<(), usvg::merman_builder::BuildError>
    + Send
    + 'a,
) -> Result<PreparedOutlinedSvg> {
    let fonts = SvgExportFonts::from_direct(
        scene,
        #[cfg(feature = "native-fonts")]
        options.font_context.as_ref(),
    );
    let paint: PaintCallback<'a> = Box::new(paint);
    prepare_with_fonts(
        ExportInput::Direct(scene, paint),
        options,
        max_bytes,
        control,
        fonts,
    )
}

fn prepare_with_fonts(
    input: ExportInput<'_>,
    options: &OutlinedSvgOptions,
    max_bytes: Option<u64>,
    control: OperationControl,
    fonts: SvgExportFonts<'_>,
) -> Result<PreparedOutlinedSvg> {
    run_recursive_svg_backend(&control, |backend_control| {
        if options.coordinates_precision > 12 || options.transforms_precision > 12 {
            return Err(ExportError::InvalidSizing(
                "SVG precision must be at most 12",
            ));
        }
        validate_embedded_image_limit(options.embedded_image_limit)?;
        let matte = options
            .matte
            .as_deref()
            .map(|text| ExportRgbaColor::parse(text).ok_or(ExportError::InvalidOutlinedSvgMatte))
            .transpose()?;
        let data_plan = input.data_plan(options.embedded_image_limit, backend_control)?;
        let metadata = input.root_metadata(backend_control)?;
        // A serialized point consumes at least one byte. Also bound the in-memory work when the
        // byte ceiling is disabled or much larger than the practical path expansion budget.
        const MAX_GLYPH_OUTLINE_UNITS: u64 = 2_000_000;
        let mut limits = svg_usvg_limits(options.embedded_image_limit, backend_control);
        limits.max_glyph_outline_units = Some(max_bytes.map_or(MAX_GLYPH_OUTLINE_UNITS, |max| {
            max.min(MAX_GLYPH_OUTLINE_UNITS)
        }) as usize);
        let tree_source = input.source();
        let fallback_css_residual = input.fallback_css_residual();
        let labels = input.labels();
        let ParsedExportSvg {
            tree,
            conversion_plan,
            has_raster_images,
            font_plan,
            #[cfg(feature = "native-fonts")]
            font_context,
        } = input.into_tree(
            &metadata,
            &limits,
            fonts,
            options.conversion_limits,
            backend_control,
        )?;
        let embedded_images = plan_embedded_images_with_presence(
            &tree,
            options.embedded_image_limit,
            data_plan,
            has_raster_images || conversion_plan.nested_svg_images > 0,
            backend_control,
        )?;
        let (title, desc) = labels();
        let mut root_options = usvg::SvgRootOptions::default();
        root_options.id = metadata.root_id;
        root_options.write_view_box = true;
        Ok(PreparedOutlinedSvg {
            tree,
            write_options: usvg::WriteOptions {
                preserve_text: false,
                coordinates_precision: options.coordinates_precision,
                transforms_precision: options.transforms_precision,
                indent: usvg::Indent::None,
                ..Default::default()
            },
            root_options,
            matte,
            title,
            desc,
            report: OutlinedSvgExportReport {
                tree_source,
                fonts: font_plan,
                conversion: conversion_plan,
                embedded_images,
                fallback_css_residual,
            },
            control: control.clone(),
            encoded_output_limit: max_bytes,
            #[cfg(feature = "native-fonts")]
            font_context,
        })
    })
}

/// Serializes a sealed SVG with outlined glyphs and a new viewport.
pub fn svg_to_outlined_svg(
    svg: &ResvgCompatibleSvg,
    options: &OutlinedSvgOptions,
) -> Result<String> {
    let control = OperationControl::new();
    run_recursive_svg_backend(&control, |control| {
        prepare_outlined_svg_controlled(svg, options, control.clone())?.encode()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sealed_svg() -> ResvgCompatibleSvg {
        let session = merman_render::environment::RenderEnvironment::deterministic()
            .begin_session()
            .unwrap();
        merman_render::svg::finalize_resvg_svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="5 6 10 20"><title>A &amp; B</title><desc>&lt;label&gt;</desc></svg>"#,
            &session,
        )
        .unwrap()
    }

    #[test]
    fn outlined_svg_preserves_accessibility_and_matte_on_an_empty_tree() {
        let output = svg_to_outlined_svg(
            &sealed_svg(),
            &OutlinedSvgOptions {
                matte: Some("#12345680".to_owned()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(output.contains(r#"viewBox="0 0 10 20""#));
        assert!(
            output.contains(r##"<rect width="10" height="20" fill="#123456" fill-opacity="0.501"##)
        );
        assert_eq!(
            merman_render::svg::extract_svg_root_metadata(&output),
            (Some("A & B".to_owned()), Some("<label>".to_owned()))
        );
        assert!(
            usvg::Tree::from_str(
                &output,
                &usvg::Options::default(),
                &usvg::Resolvers::default()
            )
            .is_ok()
        );
    }

    #[test]
    fn outlined_svg_checks_the_complete_serialization_against_the_output_limit() {
        let svg = sealed_svg();
        let options = OutlinedSvgOptions::default();
        let output = svg_to_outlined_svg(&svg, &options).unwrap();
        let control = OperationControl::new();
        let prepared = prepare_outlined_svg_controlled(&svg, &options, control.clone()).unwrap();
        let error = prepared
            .with_encoded_output_limit(Some(output.len() as u64 - 1))
            .encode()
            .unwrap_err();
        let details = error.resource_limit_details().unwrap();
        assert_eq!(
            details.limit_id,
            crate::MAX_ENCODED_OUTPUT_BYTES_RESOURCE_LIMIT_ID
        );
        assert_eq!(details.actual, output.len() as u64);
        assert!(
            control
                .terminal_checkpoint_at(merman_model::OperationPhase::Export)
                .is_err()
        );
    }

    #[test]
    fn outlined_svg_escapes_special_ids_and_preserves_root_id_through_xml_parse() {
        let session = merman_render::environment::RenderEnvironment::deterministic()
            .begin_session()
            .unwrap();
        let svg = merman_render::svg::finalize_resvg_svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg" id="inventory" viewBox="0 0 20 20"><g id="A&amp;B"><rect id="C&lt;D&gt;" width="10" height="10" fill="red"/></g></svg>"#,
            &session,
        )
        .unwrap();
        let output = svg_to_outlined_svg(&svg, &OutlinedSvgOptions::default()).unwrap();
        let doc = usvg::roxmltree::Document::parse(&output)
            .expect("outlined SVG with & and < in ids must remain valid XML");
        assert_eq!(doc.root_element().attribute("id"), Some("inventory"));
        assert!(
            doc.descendants()
                .any(|node| node.attribute("id") == Some("A&B"))
        );
        assert!(
            doc.descendants()
                .any(|node| node.attribute("id") == Some("C<D>"))
        );
    }

    #[test]
    fn outlined_svg_preserves_tiny_non_singular_root_scale() {
        let session = merman_render::environment::RenderEnvironment::deterministic()
            .begin_session()
            .unwrap();
        let svg = merman_render::svg::finalize_resvg_svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400000 400000" width="10" height="10"><rect width="400000" height="400000" fill="black"/></svg>"#,
            &session,
        )
        .unwrap();
        let output = svg_to_outlined_svg(&svg, &OutlinedSvgOptions::default()).unwrap();
        assert!(
            !output.contains("matrix(0 0 0 0"),
            "tiny root scale must not round to a singular matrix: {output}"
        );
        let reparsed = usvg::Tree::from_str(
            &output,
            &usvg::Options::default(),
            &usvg::Resolvers::default(),
        )
        .unwrap();
        assert!(reparsed.root().abs_bounding_box().unwrap().width() > 0.0);
    }

    #[test]
    fn outlined_svg_enforces_incremental_byte_cap_and_cancellation() {
        let session = merman_render::environment::RenderEnvironment::deterministic()
            .begin_session()
            .unwrap();
        let mut body =
            String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">"#);
        for i in 0..40 {
            let _ = write!(
                body,
                r##"<rect x="{i}" y="{i}" width="5" height="5" fill="#112233"/>"##
            );
        }
        body.push_str("</svg>");
        let svg = merman_render::svg::finalize_resvg_svg(&body, &session).unwrap();
        let options = OutlinedSvgOptions::default();
        let full = svg_to_outlined_svg(&svg, &options).unwrap();
        assert!(full.len() > 500);

        let limit = 200_u64;
        let prepared =
            prepare_outlined_svg_controlled(&svg, &options, OperationControl::new()).unwrap();
        let err = prepared
            .with_encoded_output_limit(Some(limit))
            .encode()
            .unwrap_err();
        let details = err.resource_limit_details().unwrap();
        assert_eq!(
            details.limit_id,
            crate::MAX_ENCODED_OUTPUT_BYTES_RESOURCE_LIMIT_ID
        );
        assert!(
            details.actual < full.len() as u64,
            "serializer should fail early before producing full output ({} vs {})",
            details.actual,
            full.len()
        );

        let cancelled = OperationControl::new();
        let prepared = prepare_outlined_svg_controlled(&svg, &options, cancelled.clone()).unwrap();
        cancelled.cancel();
        let err = prepared.encode().unwrap_err();
        assert!(matches!(err, ExportError::Cancelled(_)), "{err:?}");
    }
}
