use std::sync::Arc;

use crate::theme::ThemeOutcome;

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
use merman_model::OperationControl;

use super::RenderError;
use super::evidence::RenderEvidence;
#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
use super::map_export_error;
#[cfg(feature = "pdf")]
use super::target_admission::native_pdf_admission;
#[cfg(any(feature = "png", feature = "jpeg"))]
use super::target_admission::native_raster_admission;
#[cfg(feature = "outlined-svg")]
use super::target_admission::outlined_svg_admission;
use super::target_admission::{
    DocumentPortabilityReport, TargetAdmissionReceipt, document_portability_report,
    document_svg_admission, enforce_portability_requirement, standalone_svg_admission,
};

/// Successful SVG output and the evidence for the operation that produced it.
#[derive(Debug, Clone, PartialEq)]
pub struct SvgOutput {
    output_profile: merman_render::svg::SvgOutputProfile,
    native_math_fallback_count: usize,
    layout_adaptation: Option<merman_render::LayoutAdaptationObservation>,
    shoal_layout_frame: Option<Arc<merman_render::ShoalLayoutFrame>>,
    artifact: merman_render::svg::StandaloneSvgArtifact,
    theme_outcome: ThemeOutcome,
    evidence: RenderEvidence,
    admission: TargetAdmissionReceipt,
}

/// Completed graphical document retained as the single source for every terminal target.
///
/// The document owns its sealed native SVG and frozen family/session outcomes. Export
/// projections reuse this exact object without repeating parsing, layout, SVG emission, or terminal
/// finalization. Each terminal target evaluates its own portability; completing a document does not
/// construct a standalone-SVG target result.
/// A native font context selected before layout is retained for every native projection. Export
/// options can share that exact context but cannot replace it or add one after layout completed.
#[derive(Debug, PartialEq)]
pub struct RenderedDocument {
    layout_adaptation: Option<merman_render::LayoutAdaptationObservation>,
    shoal_layout_frame: Option<Arc<merman_render::ShoalLayoutFrame>>,
    svg: merman_render::svg::ResvgCompatibleSvg,
    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg"
    ))]
    theme_matte: Option<crate::theme::Color>,
    #[cfg(feature = "outlined-svg")]
    max_svg_bytes: Option<u64>,
    theme_outcome: Arc<ThemeOutcome>,
    evidence: Arc<RenderEvidence>,
    portability: DocumentPortabilityReport,
    #[cfg(all(
        feature = "native-fonts",
        any(
            feature = "png",
            feature = "jpeg",
            feature = "pdf",
            feature = "outlined-svg"
        )
    ))]
    native_fonts: Option<merman_export::NativeFontContext>,
    #[cfg(all(
        feature = "native-fonts",
        any(
            feature = "png",
            feature = "jpeg",
            feature = "pdf",
            feature = "outlined-svg"
        )
    ))]
    selected_native_fonts: Option<merman_export::NativeFontContext>,
}

#[cfg(any(feature = "png", feature = "jpeg"))]
struct PreparedRasterTarget<'a> {
    document: &'a RenderedDocument,
    export: merman_export::PreparedRaster,
    report: merman_export::RasterExportReport,
}

/// PNG export prepared from one completed document but not yet encoded.
#[cfg(feature = "png")]
pub struct PreparedPngExport<'a> {
    inner: PreparedRasterTarget<'a>,
}

#[cfg(feature = "png")]
impl PreparedPngExport<'_> {
    /// Rejects encoded PNG bytes over the given length after encoding.
    pub fn with_encoded_output_limit(mut self, max_bytes: Option<u64>) -> Self {
        self.inner.export = self.inner.export.with_encoded_output_limit(max_bytes);
        self
    }

    pub const fn export_report(&self) -> merman_export::RasterExportReport {
        self.inner.report
    }

    pub const fn plan(&self) -> merman_export::RasterPlan {
        self.inner.report.raster()
    }

    pub fn encode(self) -> Result<RasterOutput, RenderError> {
        let PreparedRasterTarget {
            document,
            export,
            report: _,
        } = self.inner;
        let (bytes, report) = export.encode_png_with_report().map_err(map_export_error)?;
        document.finish_raster_export(bytes, report)
    }
}

/// JPEG export prepared from one completed document but not yet encoded.
#[cfg(feature = "jpeg")]
pub struct PreparedJpegExport<'a> {
    inner: PreparedRasterTarget<'a>,
}

#[cfg(feature = "jpeg")]
impl PreparedJpegExport<'_> {
    /// Rejects encoded JPEG bytes over the given length after encoding.
    pub fn with_encoded_output_limit(mut self, max_bytes: Option<u64>) -> Self {
        self.inner.export = self.inner.export.with_encoded_output_limit(max_bytes);
        self
    }

    pub const fn export_report(&self) -> merman_export::RasterExportReport {
        self.inner.report
    }

    pub const fn plan(&self) -> merman_export::RasterPlan {
        self.inner.report.raster()
    }

    pub fn encode(self) -> Result<RasterOutput, RenderError> {
        let PreparedRasterTarget {
            document,
            export,
            report: _,
        } = self.inner;
        let (bytes, report) = export.encode_jpeg_with_report().map_err(map_export_error)?;
        document.finish_raster_export(bytes, report)
    }
}

/// PDF export prepared from one completed document but not yet encoded.
#[cfg(feature = "pdf")]
pub struct PreparedPdfExport<'a> {
    document: &'a RenderedDocument,
    export: merman_export::PreparedPdf,
    report: merman_export::PdfExportReport,
}

#[cfg(feature = "pdf")]
impl PreparedPdfExport<'_> {
    /// Rejects encoded PDF bytes over the given length after encoding.
    pub fn with_encoded_output_limit(mut self, max_bytes: Option<u64>) -> Self {
        self.export = self.export.with_encoded_output_limit(max_bytes);
        self
    }

    pub const fn export_report(&self) -> merman_export::PdfExportReport {
        self.report
    }

    pub const fn plan(&self) -> merman_export::PdfFilterImagePlan {
        self.report.filters()
    }

    pub fn encode(self) -> Result<PdfOutput, RenderError> {
        let Self {
            document,
            export,
            report: _,
        } = self;
        let (bytes, report) = export.encode_with_report().map_err(map_export_error)?;
        document.finish_pdf_export(bytes, report)
    }
}

/// Outlined SVG export prepared from one completed document but not yet serialized.
#[cfg(feature = "outlined-svg")]
pub struct PreparedOutlinedSvgExport<'a> {
    document: &'a RenderedDocument,
    export: merman_export::PreparedOutlinedSvg,
}

#[cfg(feature = "outlined-svg")]
impl PreparedOutlinedSvgExport<'_> {
    /// Rejects SVG bytes over the given length during serialization, never exceeding the
    /// document's `MaxSvgBytes` limit when configured.
    pub fn with_encoded_output_limit(mut self, max_bytes: Option<u64>) -> Self {
        self.export = self.export.with_encoded_output_limit(max_bytes);
        self
    }

    /// Returns the frozen font, conversion, and embedded-image report for this prepared export.
    pub const fn export_report(&self) -> merman_export::OutlinedSvgExportReport {
        self.export.report()
    }

    /// Serializes the outlined SVG and enforces target portability admission.
    ///
    /// # Errors
    ///
    /// Returns [`RenderError`] if serialization, font validation, cancellation, byte budgets, or
    /// portability admission fails.
    pub fn encode(self) -> Result<OutlinedSvgOutput, RenderError> {
        let (svg, export_report) = self.export.encode_with_report().map_err(map_export_error)?;
        let document = self.document;
        #[cfg(feature = "native-fonts")]
        let explicit_fonts = document
            .native_fonts
            .as_ref()
            .is_some_and(|fonts| !fonts.uses_system_fonts());
        #[cfg(not(feature = "native-fonts"))]
        let explicit_fonts = false;
        let admission =
            outlined_svg_admission(export_report, &document.portability, explicit_fonts);
        enforce_portability_requirement(&document.evidence, &admission)?;
        Ok(OutlinedSvgOutput {
            native_math_fallback_count: document
                .svg
                .finalization_report()
                .native_math_fallback_count(),
            #[cfg(feature = "layout-shoal")]
            shoal_layout_frame: document.shoal_layout_frame.clone(),
            layout_adaptation: document.layout_adaptation,
            svg,
            evidence: Arc::clone(&document.evidence),
            theme_outcome: Arc::clone(&document.theme_outcome),
            export_report,
            admission,
        })
    }
}

impl RenderedDocument {
    /// Actual width and overflow from explicitly adapted family placement.
    pub const fn layout_adaptation(&self) -> Option<merman_render::LayoutAdaptationObservation> {
        self.layout_adaptation
    }

    /// Borrows the placement hints requested for the next Shoal preview of this diagram.
    pub fn shoal_layout_frame(&self) -> Option<&merman_render::ShoalLayoutFrame> {
        self.shoal_layout_frame.as_deref()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        completion: merman_render::family::FamilyRenderCompletion<
            merman_render::svg::ResvgCompatibleSvg,
        >,
        required_capabilities: Vec<merman_render::RenderCapability>,
        theme_outcome: ThemeOutcome,
        #[cfg(any(
            feature = "png",
            feature = "jpeg",
            feature = "pdf",
            feature = "outlined-svg"
        ))]
        theme_matte: Option<crate::theme::Color>,
        #[cfg(feature = "outlined-svg")] max_svg_bytes: Option<u64>,
        #[cfg(feature = "native-fonts")] native_fonts: Option<merman_export::NativeFontContext>,
        #[cfg(feature = "native-fonts")] measurement_fallback_reason: Option<String>,
        #[cfg(all(
            feature = "native-fonts",
            any(
                feature = "png",
                feature = "jpeg",
                feature = "pdf",
                feature = "outlined-svg"
            )
        ))]
        selected_native_fonts: Option<merman_export::NativeFontContext>,
    ) -> Self {
        let layout_adaptation = completion.layout_adaptation();
        let shoal_layout_frame = completion.shoal_layout_frame();
        let (svg, family) = completion.into_output_and_report();
        let evidence = RenderEvidence::from_family(family, required_capabilities);
        #[cfg(feature = "native-fonts")]
        let evidence = evidence
            .with_native_font_diagnostics(native_fonts.as_ref(), measurement_fallback_reason);
        let evidence = Arc::new(evidence);
        let portability = document_portability_report(&svg, &evidence);
        Self {
            layout_adaptation,
            shoal_layout_frame,
            svg,
            #[cfg(any(
                feature = "png",
                feature = "jpeg",
                feature = "pdf",
                feature = "outlined-svg"
            ))]
            theme_matte: theme_matte
                .filter(|_| theme_outcome.mode == crate::theme::ThemeMode::MermaidParity),
            #[cfg(feature = "outlined-svg")]
            max_svg_bytes,
            theme_outcome: Arc::new(theme_outcome),
            evidence,
            portability,
            #[cfg(all(
                feature = "native-fonts",
                any(
                    feature = "png",
                    feature = "jpeg",
                    feature = "pdf",
                    feature = "outlined-svg"
                )
            ))]
            native_fonts,
            #[cfg(all(
                feature = "native-fonts",
                any(
                    feature = "png",
                    feature = "jpeg",
                    feature = "pdf",
                    feature = "outlined-svg"
                )
            ))]
            selected_native_fonts,
        }
    }

    /// Returns the rendered SVG markup string.
    pub fn svg(&self) -> &str {
        self.svg.as_str()
    }

    /// Borrows the immutable native SVG and resources used by every export.
    pub fn sealed_svg(&self) -> &merman_render::svg::ResvgCompatibleSvg {
        &self.svg
    }

    /// Returns the immutable render evidence captured when this document completed.
    pub fn evidence(&self) -> &RenderEvidence {
        &self.evidence
    }

    /// Reports the visual defaults used to render this document.
    pub fn theme_outcome(&self) -> &ThemeOutcome {
        &self.theme_outcome
    }

    /// Returns the document-level portability observations shared across export projections.
    pub const fn portability(&self) -> &DocumentPortabilityReport {
        &self.portability
    }

    /// Evaluates the standalone SVG target only when the caller requests that projection.
    ///
    /// Native exports use their own target outcomes and do not need this result.
    pub fn standalone_svg_admission(&self) -> TargetAdmissionReceipt {
        document_svg_admission(&self.svg, &self.portability)
    }

    #[cfg(feature = "png")]
    pub fn prepare_png_export(
        &self,
        options: &merman_export::RasterOptions,
        control: OperationControl,
    ) -> Result<PreparedPngExport<'_>, RenderError> {
        #[cfg(feature = "native-fonts")]
        let mut options = self.raster_options(options, &control)?;
        #[cfg(not(feature = "native-fonts"))]
        let mut options = options.clone();
        if options.matte.is_none() {
            options.matte = self.theme_matte.map(|color| color.to_string());
        }
        let export = merman_export::prepare_raster_controlled(self.sealed_svg(), &options, control)
            .map_err(map_export_error)?;
        let report = export.report_for_output(merman_export::RasterOutputKind::Png);
        Ok(PreparedPngExport {
            inner: PreparedRasterTarget {
                document: self,
                export,
                report,
            },
        })
    }

    #[cfg(feature = "png")]
    pub fn export_png(
        &self,
        options: &merman_export::RasterOptions,
        control: OperationControl,
    ) -> Result<RasterOutput, RenderError> {
        run_export_pipeline_on_stack(&control, |control| {
            self.prepare_png_export(options, control)?.encode()
        })
    }

    #[cfg(feature = "jpeg")]
    pub fn prepare_jpeg_export(
        &self,
        options: &merman_export::RasterOptions,
        control: OperationControl,
    ) -> Result<PreparedJpegExport<'_>, RenderError> {
        #[cfg(feature = "native-fonts")]
        let mut options = self.raster_options(options, &control)?;
        #[cfg(not(feature = "native-fonts"))]
        let mut options = options.clone();
        if options.matte.is_none() {
            options.matte = self.theme_matte.map(|color| {
                color
                    .composite(crate::theme::Color::rgb(255, 255, 255), 1.0)
                    .to_string()
            });
        }
        let export = merman_export::prepare_raster_controlled(self.sealed_svg(), &options, control)
            .map_err(map_export_error)?;
        let report = export.report_for_output(merman_export::RasterOutputKind::Jpeg);
        Ok(PreparedJpegExport {
            inner: PreparedRasterTarget {
                document: self,
                export,
                report,
            },
        })
    }

    #[cfg(feature = "jpeg")]
    pub fn export_jpeg(
        &self,
        options: &merman_export::RasterOptions,
        control: OperationControl,
    ) -> Result<RasterOutput, RenderError> {
        run_export_pipeline_on_stack(&control, |control| {
            self.prepare_jpeg_export(options, control)?.encode()
        })
    }

    #[cfg(any(feature = "png", feature = "jpeg"))]
    pub(crate) fn finish_raster_export(
        &self,
        bytes: Vec<u8>,
        export_report: merman_export::RasterExportReport,
    ) -> Result<RasterOutput, RenderError> {
        let admission = native_raster_admission(export_report, &self.portability);
        enforce_portability_requirement(&self.evidence, &admission)?;
        Ok(RasterOutput {
            native_math_fallback_count: self.svg.finalization_report().native_math_fallback_count(),
            layout_adaptation: self.layout_adaptation,
            bytes,
            evidence: Arc::clone(&self.evidence),
            theme_outcome: Arc::clone(&self.theme_outcome),
            export_report,
            admission,
        })
    }

    #[cfg(feature = "pdf")]
    pub fn prepare_pdf_export(
        &self,
        options: &merman_export::PdfOptions,
        control: OperationControl,
    ) -> Result<PreparedPdfExport<'_>, RenderError> {
        #[cfg(feature = "native-fonts")]
        let mut options = self.pdf_options(options, &control)?;
        #[cfg(not(feature = "native-fonts"))]
        let mut options = options.clone();
        if options.page_paint.is_none() {
            options.page_paint = self.theme_matte.map(|color| color.to_string());
        }
        let export = merman_export::prepare_pdf_controlled(self.sealed_svg(), &options, control)
            .map_err(map_export_error)?;
        let report = export.report();
        Ok(PreparedPdfExport {
            document: self,
            export,
            report,
        })
    }

    #[cfg(feature = "pdf")]
    pub fn export_pdf(
        &self,
        options: &merman_export::PdfOptions,
        control: OperationControl,
    ) -> Result<PdfOutput, RenderError> {
        run_export_pipeline_on_stack(&control, |control| {
            self.prepare_pdf_export(options, control)?.encode()
        })
    }

    #[cfg(feature = "outlined-svg")]
    pub fn prepare_outlined_svg_export(
        &self,
        options: &merman_export::OutlinedSvgOptions,
        control: OperationControl,
    ) -> Result<PreparedOutlinedSvgExport<'_>, RenderError> {
        self.prepare_outlined_svg_export_with_output_limit(options, None, control)
    }

    /// Prepares outlined SVG with an additional ceiling for glyph expansion and serialized bytes.
    #[cfg(feature = "outlined-svg")]
    pub fn prepare_outlined_svg_export_with_output_limit(
        &self,
        options: &merman_export::OutlinedSvgOptions,
        max_bytes: Option<u64>,
        control: OperationControl,
    ) -> Result<PreparedOutlinedSvgExport<'_>, RenderError> {
        let mut options = options.clone();
        #[cfg(feature = "native-fonts")]
        {
            options.font_context =
                self.export_font_context(options.font_context.as_ref(), &control)?;
        }
        if options.matte.is_none() {
            options.matte = self.theme_matte.map(|color| color.to_string());
        }
        let max_bytes = self.max_svg_bytes.into_iter().chain(max_bytes).min();
        let export = merman_export::prepare_outlined_svg_with_output_limit_controlled(
            self.sealed_svg(),
            &options,
            max_bytes,
            control,
        )
        .map_err(map_export_error)?;
        Ok(PreparedOutlinedSvgExport {
            document: self,
            export,
        })
    }

    #[cfg(feature = "outlined-svg")]
    pub fn export_outlined_svg(
        &self,
        options: &merman_export::OutlinedSvgOptions,
        control: OperationControl,
    ) -> Result<OutlinedSvgOutput, RenderError> {
        run_export_pipeline_on_stack(&control, |control| {
            self.prepare_outlined_svg_export(options, control)?.encode()
        })
    }

    #[cfg(all(
        feature = "native-fonts",
        any(
            feature = "png",
            feature = "jpeg",
            feature = "pdf",
            feature = "outlined-svg"
        )
    ))]
    fn export_font_context(
        &self,
        painting: Option<&merman_export::NativeFontContext>,
        control: &OperationControl,
    ) -> Result<Option<merman_export::NativeFontContext>, RenderError> {
        crate::operation_runner::checkpoint(control, merman_model::OperationPhase::Export)?;
        if let (Some(selected), Some(painting)) = (&self.selected_native_fonts, painting)
            && selected != painting
        {
            return Err(merman_export::NativeFontError::Measurement(
                "native font contexts for measurement and painting conflict; share the same context"
                    .to_owned(),
            )
            .into());
        }
        if self.selected_native_fonts.is_none() && painting.is_some() {
            return Err(merman_export::NativeFontError::Measurement(
                "native painting font context cannot be added to a completed document; select it before text measurement and native admission"
                    .to_owned(),
            )
            .into());
        }
        self.native_fonts
            .as_ref()
            .map(|fonts| {
                if fonts.shares_operation(control) {
                    control.terminal_checkpoint_at(merman_model::OperationPhase::Export)?;
                    fonts.check()?;
                    Ok(fonts.clone())
                } else {
                    fonts.for_export(control)
                }
            })
            .transpose()
            .map_err(RenderError::from)
    }

    #[cfg(all(feature = "native-fonts", any(feature = "png", feature = "jpeg")))]
    fn raster_options(
        &self,
        options: &merman_export::RasterOptions,
        control: &OperationControl,
    ) -> Result<merman_export::RasterOptions, RenderError> {
        let mut options = options.clone();
        options.font_context = self.export_font_context(options.font_context.as_ref(), control)?;
        Ok(options)
    }

    #[cfg(all(feature = "native-fonts", feature = "pdf"))]
    fn pdf_options(
        &self,
        options: &merman_export::PdfOptions,
        control: &OperationControl,
    ) -> Result<merman_export::PdfOptions, RenderError> {
        let mut options = options.clone();
        options.font_context = self.export_font_context(options.font_context.as_ref(), control)?;
        Ok(options)
    }

    #[cfg(feature = "pdf")]
    fn finish_pdf_export(
        &self,
        bytes: Vec<u8>,
        export_report: merman_export::PdfExportReport,
    ) -> Result<PdfOutput, RenderError> {
        let admission = native_pdf_admission(export_report, &self.portability);
        enforce_portability_requirement(&self.evidence, &admission)?;
        Ok(PdfOutput {
            native_math_fallback_count: self.svg.finalization_report().native_math_fallback_count(),
            layout_adaptation: self.layout_adaptation,
            bytes,
            evidence: Arc::clone(&self.evidence),
            theme_outcome: Arc::clone(&self.theme_outcome),
            export_report,
            admission,
        })
    }
}

impl SvgOutput {
    /// Identifies which producer successfully rendered this standalone SVG.
    pub const fn output_profile(&self) -> merman_render::svg::SvgOutputProfile {
        self.output_profile
    }

    /// Number of emitted math occurrences handled by native fallback.
    pub const fn native_math_fallback_count(&self) -> usize {
        self.native_math_fallback_count
    }

    /// Reports the visual defaults used to render this SVG.
    pub const fn theme_outcome(&self) -> &ThemeOutcome {
        &self.theme_outcome
    }

    /// Actual width and overflow from explicitly adapted family placement.
    pub const fn layout_adaptation(&self) -> Option<merman_render::LayoutAdaptationObservation> {
        self.layout_adaptation
    }

    /// Returns the requested placement hints after successful standalone SVG completion.
    pub fn shoal_layout_frame(&self) -> Option<&merman_render::ShoalLayoutFrame> {
        self.shoal_layout_frame.as_deref()
    }

    pub fn svg(&self) -> &str {
        self.artifact.as_str()
    }

    pub fn evidence(&self) -> &RenderEvidence {
        &self.evidence
    }

    /// Returns the target-owned admission bound to these exact SVG bytes.
    ///
    /// Every successful standalone SVG has a receipt. Ordinary `BestEffort` output is unverified
    /// for native compatibility; an explicitly resvg-safe pipeline still observes that contract.
    /// Receipts may also be host-dependent or rejected. `RequirePortable` rejects nonportable output with
    /// [`RenderError::TargetAdmission`]. Callers must inspect the receipt status, for example with
    /// `output.admission().status().is_portable()`, rather than treating receipt presence as
    /// portability. Neither policy changes the selected SVG pipeline.
    pub const fn admission(&self) -> &TargetAdmissionReceipt {
        &self.admission
    }

    /// Returns SVG text and evidence, deliberately discarding any target-admission receipt.
    pub fn into_parts(self) -> (String, RenderEvidence) {
        (self.artifact.into_string(), self.evidence)
    }

    /// Runs an [`SvgPipeline`](merman_render::svg::SvgPipeline) over this output while preserving
    /// its renderer-certified family identity, diagram metadata, and prepared-math evidence (when
    /// the output was not mutated by host passes).
    pub fn process_with_pipeline(
        &self,
        pipeline: &merman_render::svg::SvgPipeline,
        session: &merman_render::environment::RenderSession,
    ) -> Result<String, merman_render::Error> {
        self.artifact.process_with_pipeline(pipeline, session)
    }

    /// Consumes this output and runs an [`SvgPipeline`](merman_render::svg::SvgPipeline) while
    /// preserving its renderer-certified family identity, diagram metadata, and prepared-math
    /// evidence.
    pub fn into_processed_with_pipeline(
        self,
        pipeline: &merman_render::svg::SvgPipeline,
        session: &merman_render::environment::RenderSession,
    ) -> Result<String, merman_render::Error> {
        self.artifact
            .into_processed_with_pipeline(pipeline, session)
    }
}

/// Encoded PNG or JPEG bytes together with render, export, and portability evidence.
#[cfg(any(feature = "png", feature = "jpeg"))]
#[derive(Debug, Clone)]
pub struct RasterOutput {
    native_math_fallback_count: usize,
    layout_adaptation: Option<merman_render::LayoutAdaptationObservation>,
    bytes: Vec<u8>,
    evidence: Arc<RenderEvidence>,
    theme_outcome: Arc<ThemeOutcome>,
    export_report: merman_export::RasterExportReport,
    admission: TargetAdmissionReceipt,
}

#[cfg(any(feature = "png", feature = "jpeg"))]
impl RasterOutput {
    /// Number of emitted math occurrences handled by native fallback.
    pub const fn native_math_fallback_count(&self) -> usize {
        self.native_math_fallback_count
    }

    /// Actual width and overflow from explicitly adapted family placement.
    pub const fn layout_adaptation(&self) -> Option<merman_render::LayoutAdaptationObservation> {
        self.layout_adaptation
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub const fn plan(&self) -> merman_export::RasterPlan {
        self.export_report.raster()
    }

    pub fn evidence(&self) -> &RenderEvidence {
        &self.evidence
    }

    /// Reports the visual defaults used for this image.
    pub fn theme_outcome(&self) -> &ThemeOutcome {
        &self.theme_outcome
    }

    pub const fn export_report(&self) -> merman_export::RasterExportReport {
        self.export_report
    }

    pub const fn admission(&self) -> &TargetAdmissionReceipt {
        &self.admission
    }

    /// Returns the encoded bytes and deliberately discards render and target-admission evidence.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

/// Encoded vector PDF bytes together with render, export, and portability evidence.
#[cfg(feature = "pdf")]
#[derive(Debug, Clone)]
pub struct PdfOutput {
    native_math_fallback_count: usize,
    layout_adaptation: Option<merman_render::LayoutAdaptationObservation>,
    bytes: Vec<u8>,
    evidence: Arc<RenderEvidence>,
    theme_outcome: Arc<ThemeOutcome>,
    export_report: merman_export::PdfExportReport,
    admission: TargetAdmissionReceipt,
}

#[cfg(feature = "pdf")]
impl PdfOutput {
    /// Number of emitted math occurrences handled by native fallback.
    pub const fn native_math_fallback_count(&self) -> usize {
        self.native_math_fallback_count
    }

    /// Actual width and overflow from explicitly adapted family placement.
    pub const fn layout_adaptation(&self) -> Option<merman_render::LayoutAdaptationObservation> {
        self.layout_adaptation
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub const fn plan(&self) -> merman_export::PdfFilterImagePlan {
        self.export_report.filters()
    }

    pub fn evidence(&self) -> &RenderEvidence {
        &self.evidence
    }

    /// Reports the visual defaults used for this PDF.
    pub fn theme_outcome(&self) -> &ThemeOutcome {
        &self.theme_outcome
    }

    pub const fn export_report(&self) -> merman_export::PdfExportReport {
        self.export_report
    }

    pub const fn admission(&self) -> &TargetAdmissionReceipt {
        &self.admission
    }

    /// Returns the encoded bytes and deliberately discards render and target-admission evidence.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

/// Outlined SVG and the evidence for the operation that produced it.
#[cfg(feature = "outlined-svg")]
#[derive(Debug, Clone)]
pub struct OutlinedSvgOutput {
    native_math_fallback_count: usize,
    #[cfg(feature = "layout-shoal")]
    shoal_layout_frame: Option<Arc<merman_render::ShoalLayoutFrame>>,
    layout_adaptation: Option<merman_render::LayoutAdaptationObservation>,
    svg: String,
    evidence: Arc<RenderEvidence>,
    theme_outcome: Arc<ThemeOutcome>,
    export_report: merman_export::OutlinedSvgExportReport,
    admission: TargetAdmissionReceipt,
}

#[cfg(feature = "outlined-svg")]
impl OutlinedSvgOutput {
    /// Number of emitted math occurrences handled by native fallback.
    pub const fn native_math_fallback_count(&self) -> usize {
        self.native_math_fallback_count
    }

    #[cfg(feature = "layout-shoal")]
    pub fn shoal_layout_frame(&self) -> Option<&merman_render::ShoalLayoutFrame> {
        self.shoal_layout_frame.as_deref()
    }

    pub const fn layout_adaptation(&self) -> Option<merman_render::LayoutAdaptationObservation> {
        self.layout_adaptation
    }

    pub fn svg(&self) -> &str {
        &self.svg
    }

    pub fn into_svg(self) -> String {
        self.svg
    }

    pub fn evidence(&self) -> &RenderEvidence {
        &self.evidence
    }

    pub fn theme_outcome(&self) -> &ThemeOutcome {
        &self.theme_outcome
    }

    pub const fn export_report(&self) -> merman_export::OutlinedSvgExportReport {
        self.export_report
    }

    pub const fn admission(&self) -> &TargetAdmissionReceipt {
        &self.admission
    }
}

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
fn run_export_pipeline_on_stack<T, F>(control: &OperationControl, job: F) -> Result<T, RenderError>
where
    T: Send,
    F: FnOnce(OperationControl) -> Result<T, RenderError> + Send,
{
    match merman_export::run_on_export_stack_result(control, move |control| job(control.clone()))
        .map_err(map_export_error)?
    {
        Ok(value) => Ok(value),
        Err(error)
            if matches!(
                error,
                RenderError::ResourceLimitExceeded(_) | RenderError::Cancelled(_)
            ) =>
        {
            Err(error)
        }
        Err(error) => {
            crate::operation_runner::checkpoint(control, merman_model::OperationPhase::Export)?;
            Err(error)
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn finish_standalone_svg_target(
    svg: merman_render::svg::StandaloneSvgArtifact,
    output_profile: merman_render::svg::SvgOutputProfile,
    family: merman_render::family::FamilyRenderReport,
    required_capabilities: Vec<merman_render::RenderCapability>,
    control: &merman_model::OperationControl,
    layout_adaptation: Option<merman_render::LayoutAdaptationObservation>,
    shoal_layout_frame: Option<Arc<merman_render::ShoalLayoutFrame>>,
    theme_outcome: ThemeOutcome,
    #[cfg(feature = "native-fonts")] native_fonts: Option<&merman_export::NativeFontContext>,
    #[cfg(feature = "native-fonts")] measurement_fallback_reason: Option<String>,
) -> Result<SvgOutput, RenderError> {
    crate::operation_runner::checkpoint(control, merman_model::OperationPhase::Postprocess)?;
    let evidence = RenderEvidence::from_family(family, required_capabilities);
    #[cfg(feature = "native-fonts")]
    let evidence = evidence.with_native_font_diagnostics(native_fonts, measurement_fallback_reason);
    let admission = standalone_svg_admission(&svg, &evidence);
    crate::operation_runner::checkpoint(control, merman_model::OperationPhase::Postprocess)?;
    enforce_portability_requirement(&evidence, &admission)?;
    Ok(SvgOutput {
        output_profile,
        native_math_fallback_count: svg.native_math_fallback_count(),
        layout_adaptation,
        shoal_layout_frame,
        artifact: svg,
        theme_outcome,
        evidence,
        admission,
    })
}

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
/// The retained input and frozen backend plans of one terminal export.
///
/// A host may pause or reject the operation at either stage before further allocations.
/// The borrowed document or paint scene metadata is valid only during the callback.
#[non_exhaustive]
pub enum ExportPreparationStage<'a> {
    /// Before constructing a backend tree from a sealed SVG.
    SealedSvg(&'a RenderedDocument),
    /// Before constructing a backend tree from resolved paint.
    DirectPaint {
        /// Estimated retained storage of the scene, including its borrowed paint data.
        scene_bytes: u64,
        title: Option<&'a str>,
        description: Option<&'a str>,
    },
    /// Before encoding raster pixels, using the actual raster and embedded-image plan.
    #[cfg(any(feature = "png", feature = "jpeg"))]
    Raster(merman_export::RasterExportReport),
    /// Before encoding a PDF, using the actual filter and embedded-image plan.
    #[cfg(feature = "pdf")]
    Pdf(merman_export::PdfExportReport),
    /// Before serializing the resolved, outlined SVG tree.
    #[cfg(feature = "outlined-svg")]
    OutlinedSvg(merman_export::OutlinedSvgExportReport),
}

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
pub(super) struct ExportAdmission<'a, E> {
    pub(super) max_output_bytes: Option<u64>,
    pub(super) visit: &'a mut (dyn FnMut(ExportPreparationStage<'_>) -> Result<(), E> + Send),
}

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
pub(super) enum EncodedTarget<'a> {
    #[cfg(feature = "png")]
    Png(&'a merman_export::RasterOptions),
    #[cfg(feature = "jpeg")]
    Jpeg(&'a merman_export::RasterOptions),
    #[cfg(feature = "pdf")]
    Pdf(&'a merman_export::PdfOptions),
    #[cfg(feature = "outlined-svg")]
    OutlinedSvg(&'a merman_export::OutlinedSvgOptions),
}

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
impl EncodedTarget<'_> {
    fn backdrop(&self) -> (Option<&str>, Option<merman_export::ExportRgbaColor>, bool) {
        match self {
            #[cfg(feature = "png")]
            Self::Png(options) => (options.matte.as_deref(), None, false),
            #[cfg(feature = "jpeg")]
            Self::Jpeg(options) => (
                options.matte.as_deref(),
                Some(merman_export::RasterOptions::DEFAULT_JPEG_MATTE),
                false,
            ),
            #[cfg(feature = "pdf")]
            Self::Pdf(options) => (options.page_paint.as_deref(), None, false),
            #[cfg(feature = "outlined-svg")]
            Self::OutlinedSvg(options) => (options.matte.as_deref(), None, true),
        }
    }

    pub(super) fn configure(&self, request: &mut super::SvgRequest) {
        let (paint, default, capture_frame) = self.backdrop();
        if !capture_frame {
            request.layout = request.layout.clone().with_shoal_frame_capture(false);
        }
        request.environment.set_export_backdrop(paint, default);
    }

    pub(super) fn export<E: From<RenderError> + Send>(
        self,
        document: &RenderedDocument,
        control: OperationControl,
        admission: &mut ExportAdmission<'_, E>,
    ) -> Result<super::RenderOutput, E> {
        (admission.visit)(ExportPreparationStage::SealedSvg(document))?;
        merman_export::run_on_export_stack_result(&control, |control| match self {
            #[cfg(feature = "png")]
            Self::Png(options) => {
                let export = document
                    .prepare_png_export(options, control.clone())?
                    .with_encoded_output_limit(admission.max_output_bytes);
                (admission.visit)(ExportPreparationStage::Raster(export.export_report()))?;
                Ok(super::RenderOutput::Png(Some(export.encode()?)))
            }
            #[cfg(feature = "jpeg")]
            Self::Jpeg(options) => {
                let export = document
                    .prepare_jpeg_export(options, control.clone())?
                    .with_encoded_output_limit(admission.max_output_bytes);
                (admission.visit)(ExportPreparationStage::Raster(export.export_report()))?;
                Ok(super::RenderOutput::Jpeg(Some(export.encode()?)))
            }
            #[cfg(feature = "pdf")]
            Self::Pdf(options) => {
                let export = document
                    .prepare_pdf_export(options, control.clone())?
                    .with_encoded_output_limit(admission.max_output_bytes);
                (admission.visit)(ExportPreparationStage::Pdf(export.export_report()))?;
                Ok(super::RenderOutput::Pdf(Some(export.encode()?)))
            }
            #[cfg(feature = "outlined-svg")]
            Self::OutlinedSvg(options) => {
                let export = document.prepare_outlined_svg_export_with_output_limit(
                    options,
                    admission.max_output_bytes,
                    control.clone(),
                )?;
                (admission.visit)(ExportPreparationStage::OutlinedSvg(export.export_report()))?;
                Ok(super::RenderOutput::OutlinedSvg(Some(export.encode()?)))
            }
        })
        .map_err(map_export_error)?
    }
}

#[cfg(all(
    feature = "native-compact",
    any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg"
    )
))]
pub(super) use compact::CompletedPaint;

#[cfg(all(
    feature = "native-compact",
    any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg"
    )
))]
mod compact {
    use super::*;
    use crate::render::{RenderOutput, SvgEnvironment, SvgRequest};
    use crate::theme::Color;
    use merman_export::usvg::{self, merman_builder as native};
    use merman_render::family::{CompactExportCompletion, FamilyRenderArtifact, compact_paint::*};
    use merman_render::resources::ResourceLimitId;
    use native::BuildError;

    enum EncodedPaint {
        #[cfg(feature = "png")]
        Png(Vec<u8>, merman_export::RasterExportReport),
        #[cfg(feature = "jpeg")]
        Jpeg(Vec<u8>, merman_export::RasterExportReport),
        #[cfg(feature = "pdf")]
        Pdf(Vec<u8>, merman_export::PdfExportReport),
        #[cfg(feature = "outlined-svg")]
        OutlinedSvg(String, merman_export::OutlinedSvgExportReport),
    }

    pub(in crate::render) struct CompletedPaint<E>(
        CompactExportCompletion<Result<EncodedPaint, E>>,
    );

    impl EncodedTarget<'_> {
        pub(in crate::render) fn try_direct<E: From<RenderError> + Send>(
            &self,
            artifact: &FamilyRenderArtifact<'_>,
            request: &SvgRequest,
            control: &OperationControl,
            matte: Option<Color>,
            admission: &mut ExportAdmission<'_, E>,
        ) -> Result<Option<CompletedPaint<E>>, RenderError> {
            // Explicit pipelines retain their generation, publication and postprocessor semantics.
            if (request.pipeline.is_some() && !request.environment.export_pipeline_is_default)
                || request.debug.flowchart_edge_trace.is_some()
            {
                return Ok(None);
            }
            Ok(artifact
                .with_compact_export_scene(
                    &request.options,
                    &request.debug,
                    |scene, layers, root_id, session| {
                        let canvas = match scene.viewport.canvas {
                            Some(canvas) if canvas.alpha == 1.0 => Some(fill(canvas)),
                            // The encoder paints an explicit opaque matte behind an unpainted scene.
                            None if self.has_opaque_matte() => None,
                            _ => return Ok(None),
                        };
                        if layers.paths.iter().any(|row| !row.is_empty()) {
                            return Ok(None);
                        }
                        let mut groups = Vec::with_capacity(scene.groups.len());
                        let mut scene_bytes = std::mem::size_of_val(scene.groups) as u64;
                        scene_bytes =
                            scene_bytes.saturating_add(std::mem::size_of_val(scene.markers) as u64);
                        for marker in scene.markers {
                            scene_bytes = scene_bytes
                                .saturating_add(std::mem::size_of_val(marker.commands) as u64);
                            scene_bytes = scene_bytes
                                .saturating_add(std::mem::size_of_val(marker.extra_parts) as u64);
                            for part in marker.extra_parts {
                                scene_bytes = scene_bytes
                                    .saturating_add(std::mem::size_of_val(part.commands) as u64);
                            }
                        }
                        let mut has_text = false;
                        let meter = session.work_meter();
                        for group in scene.groups {
                            meter.charge_emit_work(1)?;
                            scene_bytes = scene_bytes
                                .saturating_add(std::mem::size_of_val(group.items) as u64);
                            for item in group.items {
                                let work =
                                    match item {
                                        SceneItem::WindowedPath { .. }
                                        | SceneItem::TextWithFontStack { .. } => return Ok(None),
                                        SceneItem::Text(text) => {
                                            if requires_svg_text_normalization(text.text) {
                                                return Ok(None);
                                            }
                                            has_text |= !text.text.is_empty();
                                            scene_bytes =
                                                scene_bytes.saturating_add(text.text.len() as u64);
                                            text.text.len().div_ceil(64)
                                        }
                                        SceneItem::TextRuns(text) => {
                                            scene_bytes =
                                                scene_bytes
                                                    .saturating_add(
                                                        std::mem::size_of_val(text.runs) as u64,
                                                    );
                                            for run in text.runs {
                                                meter.charge_emit_work(
                                                    1 + run.text.len().div_ceil(64),
                                                )?;
                                                if requires_svg_text_normalization(run.text) {
                                                    return Ok(None);
                                                }
                                                has_text |= !run.text.is_empty();
                                                scene_bytes = scene_bytes
                                                    .saturating_add(run.text.len() as u64);
                                            }
                                            0
                                        }
                                        SceneItem::Path(path)
                                        | SceneItem::ViewportPath { path, .. } => {
                                            scene_bytes = scene_bytes.saturating_add(
                                                std::mem::size_of_val(path.commands) as u64,
                                            );
                                            path.commands.len()
                                        }
                                        SceneItem::Polygon(polygon) => {
                                            scene_bytes = scene_bytes.saturating_add(
                                                std::mem::size_of_val(polygon.points) as u64,
                                            );
                                            polygon.points.len()
                                        }
                                        _ => 0,
                                    };
                                meter.charge_emit_work(1 + work)?;
                            }
                            groups.push(PaintGroup {
                                id: group.id.map(|id| id.semantic_str()),
                                effects: group.effects.copied().unwrap_or_default(),
                                items: group.items,
                            });
                        }
                        let viewport = scene.viewport;
                        let metadata = scene.metadata;
                        let markers = scene.markers;
                        scene_bytes = scene_bytes
                            .saturating_add(std::mem::size_of_val(groups.as_slice()) as u64);
                        // A host rejection terminates this export with the original error.
                        if let Err(error) = (admission.visit)(ExportPreparationStage::DirectPaint {
                            scene_bytes,
                            title: metadata.title,
                            description: metadata.description,
                        }) {
                            return Ok(Some(Err(error)));
                        }
                        let result =
                            merman_export::run_on_export_stack_result(control, |control| {
                                let size = usvg::Size::from_wh(
                                    scalar(viewport.width),
                                    scalar(viewport.height),
                                )
                                .ok_or_else(invalid_geometry)?;
                                let view_box = rect(viewport.view_box)
                                    .ok()
                                    .and_then(|rect| rect.to_non_zero_rect())
                                    .ok_or_else(invalid_geometry)?;
                                let policy = session.resource_policy();
                                let mut limits = native::Limits::default();
                                limits.max_elements = limits
                                    .max_elements
                                    .min(
                                        policy
                                            .value(ResourceLimitId::MaxSvgElements)
                                            .unwrap_or(usize::MAX),
                                    )
                                    .min(
                                        policy
                                            .value(ResourceLimitId::SvgBackendTreeNodes)
                                            .unwrap_or(usize::MAX),
                                    );
                                let input = merman_export::DirectPaintScene {
                                    viewport: native::Viewport {
                                        size,
                                        view_box,
                                        canvas,
                                    },
                                    root_id: Some(root_id),
                                    title: metadata.title,
                                    description: metadata.description,
                                    has_text,
                                    font_catalog: session.font_catalog(),
                                    font_source_policy: session.font_source_policy(),
                                    limits,
                                };
                                self.encode_direct(
                                    &input,
                                    &groups,
                                    markers,
                                    &request.environment,
                                    control.clone(),
                                    matte,
                                    admission,
                                )
                            })
                            .map_err(map_export_error);
                        Ok(Some(result.map_err(E::from).and_then(|result| result)))
                    },
                )?
                .map(CompletedPaint))
        }

        fn has_opaque_matte(&self) -> bool {
            let (paint, _, _) = self.backdrop();
            paint
                .and_then(merman_export::ExportRgbaColor::parse)
                .is_some_and(merman_export::ExportRgbaColor::is_opaque)
        }

        fn encode_direct<E: From<RenderError> + Send>(
            &self,
            input: &merman_export::DirectPaintScene<'_>,
            groups: &[PaintGroup<'_>],
            markers: &[SceneMarker<'_>],
            environment: &SvgEnvironment,
            control: OperationControl,
            matte: Option<Color>,
            admission: &mut ExportAdmission<'_, E>,
        ) -> Result<EncodedPaint, E> {
            #[cfg(feature = "native-fonts")]
            environment.check_native_fonts()?;
            let _ = environment;
            let paint = |builder: &mut native::Builder<'_>| {
                paint_scene(groups, markers, input.root_id.unwrap_or_default(), builder)
            };
            let result = match self {
                #[cfg(feature = "png")]
                Self::Png(options) => {
                    let mut options = (*options).clone();
                    #[cfg(feature = "native-fonts")]
                    {
                        options.font_context = environment.native_fonts.clone();
                    }
                    if options.matte.is_none() {
                        options.matte = matte.map(|color| color.to_string());
                    }
                    let export = merman_export::prepare_direct_raster_controlled(
                        input, &options, control, paint,
                    )
                    .map_err(map_export_error)?
                    .with_encoded_output_limit(admission.max_output_bytes);
                    (admission.visit)(ExportPreparationStage::Raster(
                        export.report_for_output(merman_export::RasterOutputKind::Png),
                    ))?;
                    let (bytes, report) =
                        export.encode_png_with_report().map_err(map_export_error)?;
                    EncodedPaint::Png(bytes, report)
                }
                #[cfg(feature = "jpeg")]
                Self::Jpeg(options) => {
                    let mut options = (*options).clone();
                    #[cfg(feature = "native-fonts")]
                    {
                        options.font_context = environment.native_fonts.clone();
                    }
                    if options.matte.is_none() {
                        options.matte = matte.map(|color| {
                            color.composite(Color::rgb(255, 255, 255), 1.0).to_string()
                        });
                    }
                    let export = merman_export::prepare_direct_raster_controlled(
                        input, &options, control, paint,
                    )
                    .map_err(map_export_error)?
                    .with_encoded_output_limit(admission.max_output_bytes);
                    (admission.visit)(ExportPreparationStage::Raster(
                        export.report_for_output(merman_export::RasterOutputKind::Jpeg),
                    ))?;
                    let (bytes, report) =
                        export.encode_jpeg_with_report().map_err(map_export_error)?;
                    EncodedPaint::Jpeg(bytes, report)
                }
                #[cfg(feature = "pdf")]
                Self::Pdf(options) => {
                    let mut options = (*options).clone();
                    #[cfg(feature = "native-fonts")]
                    {
                        options.font_context = environment.native_fonts.clone();
                    }
                    if options.page_paint.is_none() {
                        options.page_paint = matte.map(|color| color.to_string());
                    }
                    let export = merman_export::prepare_direct_pdf_controlled(
                        input, &options, control, paint,
                    )
                    .map_err(map_export_error)?
                    .with_encoded_output_limit(admission.max_output_bytes);
                    (admission.visit)(ExportPreparationStage::Pdf(export.report()))?;
                    let (bytes, report) = export.encode_with_report().map_err(map_export_error)?;
                    EncodedPaint::Pdf(bytes, report)
                }
                #[cfg(feature = "outlined-svg")]
                Self::OutlinedSvg(options) => {
                    let mut options = (*options).clone();
                    #[cfg(feature = "native-fonts")]
                    {
                        options.font_context = environment.native_fonts.clone();
                    }
                    if options.matte.is_none() {
                        options.matte = matte.map(|color| color.to_string());
                    }
                    let max_bytes = environment
                        .resource_policy()
                        .value(ResourceLimitId::MaxSvgBytes)
                        .map(|limit| limit as u64);
                    let max_bytes = max_bytes
                        .into_iter()
                        .chain(admission.max_output_bytes)
                        .min();
                    let export = merman_export::prepare_direct_outlined_svg_controlled(
                        input, &options, max_bytes, control, paint,
                    )
                    .map_err(map_export_error)?;
                    (admission.visit)(ExportPreparationStage::OutlinedSvg(export.report()))?;
                    let (svg, report) = export.encode_with_report().map_err(map_export_error)?;
                    EncodedPaint::OutlinedSvg(svg, report)
                }
            };
            Ok(result)
        }
    }

    impl<E: From<RenderError>> CompletedPaint<E> {
        pub(in crate::render) fn finish(
            self,
            environment: &SvgEnvironment,
            theme_outcome: ThemeOutcome,
        ) -> Result<RenderOutput, E> {
            let layout_adaptation = self.0.layout_adaptation();
            #[cfg(all(feature = "outlined-svg", feature = "layout-shoal"))]
            let shoal_layout_frame = self.0.shoal_layout_frame();
            let ((encoded, capabilities), family) = self.0.into_output_and_report();
            let encoded = encoded?;
            let evidence = RenderEvidence::from_family(family, capabilities);
            #[cfg(feature = "native-fonts")]
            let evidence = evidence.with_native_font_diagnostics(
                environment.native_fonts.as_ref(),
                environment.native_font_fallback_reason.clone(),
            );
            let _ = environment;
            let evidence = Arc::new(evidence);
            let theme_outcome = Arc::new(theme_outcome);
            let portability = super::super::target_admission::compact_export_portability(&evidence);
            let output = match encoded {
                #[cfg(feature = "png")]
                EncodedPaint::Png(bytes, report) => {
                    let admission = native_raster_admission(report, &portability);
                    enforce_portability_requirement(&evidence, &admission)
                        .map_err(RenderError::from)?;
                    RenderOutput::Png(Some(RasterOutput {
                        native_math_fallback_count: 0,
                        layout_adaptation,
                        bytes,
                        evidence,
                        theme_outcome,
                        export_report: report,
                        admission,
                    }))
                }
                #[cfg(feature = "jpeg")]
                EncodedPaint::Jpeg(bytes, report) => {
                    let admission = native_raster_admission(report, &portability);
                    enforce_portability_requirement(&evidence, &admission)
                        .map_err(RenderError::from)?;
                    RenderOutput::Jpeg(Some(RasterOutput {
                        native_math_fallback_count: 0,
                        layout_adaptation,
                        bytes,
                        evidence,
                        theme_outcome,
                        export_report: report,
                        admission,
                    }))
                }
                #[cfg(feature = "pdf")]
                EncodedPaint::Pdf(bytes, report) => {
                    let admission = native_pdf_admission(report, &portability);
                    enforce_portability_requirement(&evidence, &admission)
                        .map_err(RenderError::from)?;
                    RenderOutput::Pdf(Some(PdfOutput {
                        native_math_fallback_count: 0,
                        layout_adaptation,
                        bytes,
                        evidence,
                        theme_outcome,
                        export_report: report,
                        admission,
                    }))
                }
                #[cfg(feature = "outlined-svg")]
                EncodedPaint::OutlinedSvg(svg, report) => {
                    #[cfg(feature = "native-fonts")]
                    let explicit_fonts = environment
                        .native_fonts
                        .as_ref()
                        .is_some_and(|fonts| !fonts.uses_system_fonts());
                    #[cfg(not(feature = "native-fonts"))]
                    let explicit_fonts = false;
                    let admission = outlined_svg_admission(report, &portability, explicit_fonts);
                    enforce_portability_requirement(&evidence, &admission)
                        .map_err(RenderError::from)?;
                    RenderOutput::OutlinedSvg(Some(OutlinedSvgOutput {
                        native_math_fallback_count: 0,
                        layout_adaptation,
                        #[cfg(feature = "layout-shoal")]
                        shoal_layout_frame,
                        svg,
                        evidence,
                        theme_outcome,
                        export_report: report,
                        admission,
                    }))
                }
            };
            Ok(output)
        }
    }

    fn requires_svg_text_normalization(text: &str) -> bool {
        text.starts_with(' ')
            || text.ends_with(' ')
            || text.contains("  ")
            || text
                .chars()
                .any(|ch| matches!(ch, '\0'..='\u{1f}' | '\u{fffe}' | '\u{ffff}'))
    }

    fn invalid_geometry() -> RenderError {
        merman_render::Error::InvalidModel {
            message: "invalid compact export viewport".to_owned(),
        }
        .into()
    }

    fn scalar(value: f64) -> f32 {
        canonicalize_number(value) as f32
    }
    fn point(value: [f64; 2]) -> [f32; 2] {
        value.map(scalar)
    }

    fn rect(bounds: SceneBox) -> Result<usvg::Rect, BuildError> {
        usvg::Rect::from_xywh(
            scalar(bounds.x),
            scalar(bounds.y),
            scalar(bounds.width),
            scalar(bounds.height),
        )
        .ok_or(BuildError::InvalidGeometry)
    }

    fn fill(color: SceneColor) -> native::SolidFill {
        native::SolidFill {
            color: usvg::Color::new_rgb(
                color.red.round() as u8,
                color.green.round() as u8,
                color.blue.round() as u8,
            ),
            opacity: usvg::Opacity::new_clamped(scalar(color.alpha)),
            rule: usvg::FillRule::NonZero,
        }
    }

    fn paint(paint: ScenePaint, dash: &[f32]) -> native::PathPaint<'_> {
        native::PathPaint {
            fill: paint.fill.map(fill),
            stroke: paint.stroke.and_then(|stroke| {
                let color = fill(stroke.color);
                Some(native::SolidStroke {
                    color: color.color,
                    opacity: color.opacity,
                    width: usvg::StrokeWidth::new(scalar(stroke.width))?,
                    cap: match stroke.line_cap {
                        SceneLineCap::Butt => usvg::LineCap::Butt,
                        SceneLineCap::Round => usvg::LineCap::Round,
                        SceneLineCap::Square => usvg::LineCap::Square,
                    },
                    join: match stroke.line_join {
                        SceneLineJoin::Miter => usvg::LineJoin::Miter,
                        SceneLineJoin::Round => usvg::LineJoin::Round,
                        SceneLineJoin::Bevel => usvg::LineJoin::Bevel,
                    },
                    miter_limit: usvg::StrokeMiterlimit::default(),
                    dashes: dash,
                    dash_offset: 0.0,
                })
            }),
        }
    }

    fn dash(paint: ScenePaint) -> Option<[f32; 2]> {
        paint.stroke.and_then(|stroke| stroke.dash).map(point)
    }

    fn commands(commands: &[ScenePathCommand]) -> Vec<native::Command> {
        let point = |values: [f64; 2]| values.map(canonicalize_number);
        commands
            .iter()
            .map(|command| match *command {
                ScenePathCommand::MoveTo(end) => native::Command::MoveTo(point(end)),
                ScenePathCommand::LineTo(end) => native::Command::LineTo(point(end)),
                ScenePathCommand::QuadTo { control, end } => {
                    native::Command::QuadTo(point(control), point(end))
                }
                ScenePathCommand::CubicTo {
                    control1,
                    control2,
                    end,
                } => native::Command::CubicTo(point(control1), point(control2), point(end)),
                ScenePathCommand::ArcTo {
                    radii,
                    x_axis_rotation_deg,
                    large_arc,
                    clockwise,
                    end,
                } => native::Command::ArcTo {
                    radii: point(radii),
                    rotation_degrees: canonicalize_number(x_axis_rotation_deg),
                    large_arc,
                    sweep: clockwise,
                    end: point(end),
                },
                ScenePathCommand::Close => native::Command::Close,
            })
            .collect()
    }

    struct MarkerPart {
        commands: Vec<native::Command>,
        paint: ScenePaint,
        dash: Option<[f32; 2]>,
    }

    impl MarkerPart {
        fn new(commands_: &[ScenePathCommand], mut paint: ScenePaint, round: bool) -> Self {
            if round && let Some(stroke) = &mut paint.stroke {
                stroke.line_cap = SceneLineCap::Round;
                stroke.line_join = SceneLineJoin::Round;
            }
            Self {
                commands: commands(commands_),
                paint,
                dash: dash(paint),
            }
        }

        fn project(&self) -> native::MarkerPart<'_> {
            native::MarkerPart {
                shape: native::Shape::Path(&self.commands),
                paint: paint(self.paint, self.dash.as_slice().as_flattened()),
            }
        }
    }

    fn marker<'a>(
        definition: &SceneMarker<'_>,
        parts: &'a [native::MarkerPart<'a>],
    ) -> Result<native::Marker<'a>, BuildError> {
        Ok(native::Marker {
            size: usvg::Size::from_wh(scalar(definition.width), scalar(definition.height))
                .ok_or(BuildError::InvalidGeometry)?,
            view_box: definition
                .view_box
                .map(|bounds| {
                    rect(bounds)?
                        .to_non_zero_rect()
                        .ok_or(BuildError::InvalidGeometry)
                })
                .transpose()?,
            reference: point(definition.reference),
            scale_with_stroke: matches!(definition.units, SceneMarkerUnits::StrokeWidth),
            orient: match definition.orient {
                SceneMarkerOrient::Auto => native::MarkerOrient::Auto,
                SceneMarkerOrient::AutoStartReverse => native::MarkerOrient::AutoStartReverse,
                SceneMarkerOrient::Angle(degrees) => native::MarkerOrient::Angle(scalar(degrees)),
            },
            overflow_visible: definition
                .overflow_visible
                .unwrap_or(definition.round_stroke),
            parts,
        })
    }

    struct PaintGroup<'a> {
        id: Option<&'a str>,
        effects: SceneGroupEffects,
        items: &'a [SceneItem<'a>],
    }

    fn paint_scene(
        groups: &[PaintGroup<'_>],
        markers: &[SceneMarker<'_>],
        root_id: &str,
        builder: &mut native::Builder<'_>,
    ) -> Result<(), BuildError> {
        let storage: Vec<Vec<_>> =
            markers
                .iter()
                .map(|marker| {
                    std::iter::once(MarkerPart::new(
                        marker.commands,
                        marker.paint,
                        marker.round_stroke,
                    ))
                    .chain(marker.extra_parts.iter().map(|part| {
                        MarkerPart::new(part.commands, part.paint, marker.round_stroke)
                    }))
                    .collect()
                })
                .collect();
        let parts: Vec<Vec<_>> = storage
            .iter()
            .map(|parts| parts.iter().map(MarkerPart::project).collect())
            .collect();
        let markers = markers
            .iter()
            .zip(&parts)
            .map(|(definition, parts)| marker(definition, parts))
            .collect::<Result<Vec<_>, _>>()?;
        for (index, group) in groups.iter().enumerate() {
            let id = group.id.map(|id| format!("{root_id}-g{index}-{id}"));
            let effects = group.effects;
            let transform = effects
                .transform
                .map_or_else(usvg::Transform::default, |transform| {
                    let [[sx, ky], [kx, sy]] = transform.columns.map(point);
                    let [tx, ty] = point(transform.translation);
                    usvg::Transform::from_row(sx, ky, kx, sy, tx, ty)
                });
            builder.group(
                native::GroupSpec {
                    id: id.as_deref().unwrap_or_default(),
                    transform,
                    opacity: effects
                        .opacity
                        .map(|opacity| usvg::Opacity::new_clamped(scalar(opacity))),
                    clip: effects.clip.map(rect).transpose()?,
                },
                |builder| {
                    for item in group.items {
                        paint_item(*item, &markers, builder)?;
                    }
                    Ok(())
                },
            )?;
        }
        Ok(())
    }

    fn paint_item(
        item: SceneItem<'_>,
        markers: &[native::Marker<'_>],
        builder: &mut native::Builder<'_>,
    ) -> Result<(), BuildError> {
        let marker = |reference: Option<SceneMarkerRef>| {
            reference
                .map(|reference| markers.get(reference.0).ok_or(BuildError::InvalidGeometry))
                .transpose()
        };
        let paint_path = |builder: &mut native::Builder<'_>, path: ScenePath<'_>| {
            builder.check_path_input(path.commands.len())?;
            let dash = dash(path.paint);
            builder.path(
                &commands(path.commands),
                paint(path.paint, dash.as_slice().as_flattened()),
                path.paint.stroke.map_or(1.0, |stroke| scalar(stroke.width)),
                marker(path.start_marker)?.copied(),
                marker(path.end_marker)?.copied(),
            )
        };
        let paint_rect = |builder: &mut native::Builder<'_>, shape: SceneRect| {
            let dash = dash(shape.paint);
            builder.shape(
                native::Shape::Rect {
                    bounds: rect(shape.bounds)?,
                    radii: [scalar(shape.radius); 2],
                },
                paint(shape.paint, dash.as_slice().as_flattened()),
            )
        };
        let clip_spec = |clip| {
            Ok(native::GroupSpec {
                clip: Some(rect(clip)?),
                ..Default::default()
            })
        };
        match item {
            SceneItem::Rect(shape) => paint_rect(builder, shape),
            SceneItem::Circle(shape) => {
                let dash = dash(shape.paint);
                builder.shape(
                    native::Shape::Circle {
                        center: point(shape.center),
                        radius: scalar(shape.radius),
                    },
                    paint(shape.paint, dash.as_slice().as_flattened()),
                )
            }
            SceneItem::Ellipse(shape) => {
                let dash = dash(shape.paint);
                builder.shape(
                    native::Shape::Ellipse {
                        center: point(shape.center),
                        radii: point(shape.radii),
                    },
                    paint(shape.paint, dash.as_slice().as_flattened()),
                )
            }
            SceneItem::Polygon(shape) => {
                builder.check_path_input(shape.points.len())?;
                let dash = dash(shape.paint);
                let points: Vec<_> = shape
                    .points
                    .iter()
                    .map(|[x, y]| {
                        [
                            canonicalize_number(x + shape.offset[0]),
                            canonicalize_number(y + shape.offset[1]),
                        ]
                    })
                    .collect();
                builder.shape(
                    native::Shape::Polygon(&points),
                    paint(shape.paint, dash.as_slice().as_flattened()),
                )
            }
            SceneItem::Path(path) => paint_path(builder, path),
            SceneItem::ViewportPath { path, clip } => {
                builder.group(clip_spec(clip)?, |builder| paint_path(builder, path))
            }
            SceneItem::ViewportRect { rect, clip } => {
                builder.group(clip_spec(clip)?, |builder| paint_rect(builder, rect))
            }
            SceneItem::Text(text) => paint_text(builder, text),
            SceneItem::TextRuns(text) => {
                let families: Vec<_> = text
                    .style
                    .families
                    .iter()
                    .copied()
                    .map(font_family)
                    .collect();
                builder.text(
                    text_style(
                        text.style,
                        &families,
                        text.anchor,
                        text.baseline,
                        text.text_length,
                    ),
                    text.runs
                        .iter()
                        .map(|run| text_run(run.text, run.position, run.dy)),
                )
            }
            SceneItem::WindowedPath { .. } | SceneItem::TextWithFontStack { .. } => {
                Err(BuildError::InvalidGeometry)
            }
        }
    }

    fn font_family(family: SceneFontFamily<'_>) -> usvg::FontFamily {
        use usvg::FontFamily;
        match family {
            SceneFontFamily::Named(name) => FontFamily::Named(name.to_owned()),
            SceneFontFamily::Generic(generic) => match generic.id() {
                "serif" => FontFamily::Serif,
                "sans-serif" => FontFamily::SansSerif,
                "monospace" => FontFamily::Monospace,
                "fantasy" => FontFamily::Fantasy,
                "cursive" => FontFamily::Cursive,
                name => FontFamily::Named(name.to_owned()),
            },
        }
    }

    fn paint_text(
        builder: &mut native::Builder<'_>,
        text: SceneText<'_>,
    ) -> Result<(), BuildError> {
        let families: Vec<_> = text
            .style
            .families
            .iter()
            .copied()
            .map(font_family)
            .collect();
        builder.text(
            text_style(text.style, &families, text.anchor, text.baseline, None),
            [text_run(text.text, text.position, text.dy)],
        )
    }

    fn text_run(text: &str, position: [f64; 2], dy: f64) -> native::TextRun<'_> {
        native::TextRun {
            text,
            position: point(position),
            dy: scalar(dy),
        }
    }

    fn text_style<'a>(
        style: SceneTextStyle<'_>,
        families: &'a [usvg::FontFamily],
        anchor: SceneTextAnchor,
        baseline: SceneTextBaseline,
        text_length: Option<f64>,
    ) -> native::TextStyle<'a> {
        let (baseline, alignment) = match baseline {
            SceneTextBaseline::Alphabetic => (
                usvg::DominantBaseline::Alphabetic,
                usvg::AlignmentBaseline::Alphabetic,
            ),
            SceneTextBaseline::Central => (
                usvg::DominantBaseline::Central,
                usvg::AlignmentBaseline::Central,
            ),
            SceneTextBaseline::Middle => (
                usvg::DominantBaseline::Middle,
                usvg::AlignmentBaseline::Middle,
            ),
        };
        native::TextStyle {
            families,
            size: scalar(style.size),
            weight: style.weight,
            style: match style.style.id() {
                "italic" => usvg::FontStyle::Italic,
                "oblique" => usvg::FontStyle::Oblique,
                _ => usvg::FontStyle::Normal,
            },
            anchor: match anchor {
                SceneTextAnchor::Start => usvg::TextAnchor::Start,
                SceneTextAnchor::Middle => usvg::TextAnchor::Middle,
                SceneTextAnchor::End => usvg::TextAnchor::End,
            },
            baseline,
            alignment,
            fill: fill(style.fill),
            text_length: text_length.map(scalar),
        }
    }
}
