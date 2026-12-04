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
    native_math_fallback_count: usize,
    layout_adaptation: Option<merman_render::LayoutAdaptationObservation>,
    shoal_layout_frame: Option<Arc<merman_render::ShoalLayoutFrame>>,
    svg: String,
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
        &self.svg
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
        (self.svg, self.evidence)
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
        native_math_fallback_count: svg.native_math_fallback_count(),
        layout_adaptation,
        shoal_layout_frame,
        svg: svg.into_string(),
        theme_outcome,
        evidence,
        admission,
    })
}
