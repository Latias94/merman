#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
use super::fonts::PreparedRawSvgFonts;
#[cfg(feature = "svg")]
use super::prepare::{PreparedGraphicalOutput, PreparedGraphicalRender, PreparedGraphicalSource};
use super::prepare::{PreparedSingleOutput, PreparedWorkflow};
#[cfg(feature = "markdown")]
use super::svg_pipeline::svg_metadata_for_document;
use crate::error::CliError;
use crate::io::write_output;
#[cfg(feature = "markdown")]
use crate::resources::CheckedBytes;
use crate::runtime::RunContext;
#[cfg(feature = "svg")]
use crate::runtime::SharedWriter;

pub(crate) fn execute_render(
    prepared: PreparedWorkflow,
    context: &mut RunContext,
) -> Result<(), CliError> {
    match prepared {
        PreparedWorkflow::Single(single) => {
            let artifact = match &single.output {
                #[cfg(feature = "ascii")]
                PreparedSingleOutput::Text(text) => {
                    let mut permit = text
                        .admission
                        .acquire_initial_controlled(single.source.len(), &single.control)?;
                    let bytes = {
                        let output = text
                            .renderer
                            .render(merman::RenderRequest::new(
                                &single.source,
                                merman::RenderTarget::Ascii(text.request.clone()),
                                single.control.clone(),
                            ))
                            .map_err(|error| {
                                map_ascii_render_error(error, text.request.resources)
                            })?;
                        let merman::RenderOutput::Ascii(Some(rendered)) = output else {
                            return Err(CliError::NoDiagram);
                        };
                        if text.report {
                            ascii_report_json(&rendered)?
                        } else {
                            rendered.into_bytes()
                        }
                    };
                    permit.retain_output(bytes.capacity())?;
                    ExecutedArtifact {
                        output: MaterializedArtifact::bytes(bytes),
                        _permit: permit,
                    }
                }
                #[cfg(feature = "svg")]
                PreparedSingleOutput::Graphical { renderer, .. } => execute_graphical(
                    renderer,
                    &single.source,
                    &single.control,
                    &context.stderr,
                    None,
                    #[cfg(feature = "markdown")]
                    false,
                )?,
            };
            let destination = match &single.output {
                #[cfg(feature = "ascii")]
                PreparedSingleOutput::Text(text) => &text.destination,
                #[cfg(feature = "svg")]
                PreparedSingleOutput::Graphical { destination, .. } => destination,
            };
            write_output(
                destination,
                artifact.output.payload.as_bytes(),
                &single.control,
                &single.publications,
                &context.stdout,
                context.publication.as_mut(),
            )?;
            #[cfg(feature = "layout-shoal")]
            if let Some((path, bytes)) = &artifact.output.preview_frame {
                context.publication.publish_preview_frame(
                    path,
                    bytes,
                    &single.publications,
                    &single.control,
                )?;
            }
            Ok(())
        }
        #[cfg(feature = "markdown")]
        PreparedWorkflow::Markdown(batch) => crate::batch::execute(*batch, context),
    }
}

#[cfg(feature = "ascii")]
fn ascii_report_json(output: &merman::ascii::AsciiOutput) -> Result<Vec<u8>, CliError> {
    if output.encoding != merman::ascii::AsciiOutputEncoding::Plain {
        return Err(CliError::AsciiReportRequiresPlain);
    }
    serde_json::to_vec(&output.report()).map_err(CliError::json_output)
}

#[cfg(feature = "ascii")]
fn map_ascii_render_error(
    error: merman::RenderError,
    resources: merman::ascii::AsciiResourcePolicy,
) -> CliError {
    match error {
        merman::RenderError::Ascii(error) => {
            CliError::Ascii(Box::new(merman::ascii::AsciiDiagnostic::from(error)))
        }
        merman::RenderError::ResourceLimitExceeded(error) => {
            let profile = error
                .provenance
                .as_ref()
                .and_then(|provenance| provenance.profile)
                .unwrap_or_else(|| resources.profile());
            CliError::ascii_resource(error, profile)
        }
        other => CliError::from(other),
    }
}

#[cfg(feature = "svg")]
pub(crate) fn execute_graphical(
    prepared: &PreparedGraphicalRender,
    source: &str,
    control: &merman::OperationControl,
    stderr: &SharedWriter,
    chart: Option<u64>,
    #[cfg(feature = "markdown")] writes_document: bool,
) -> Result<ExecutedArtifact, CliError> {
    execute_graphical_with_pipeline(
        prepared,
        &prepared.pipeline,
        source,
        control,
        stderr,
        chart,
        #[cfg(feature = "markdown")]
        writes_document,
    )
    .map_err(CliError::with_graphical_limit_help)
    .map_err(CliError::with_native_math_fallback_help)
}

#[cfg(feature = "rustdoc")]
pub(crate) fn execute_rustdoc_svg_raw<T>(
    prepared: &PreparedGraphicalRender,
    pipeline: &merman::svg::SvgPipeline,
    source: &str,
    control: &merman::OperationControl,
    stderr: &SharedWriter,
    collect: impl FnOnce(String) -> T,
) -> Result<T, CliError> {
    let artifact =
        execute_graphical_with_pipeline(prepared, pipeline, source, control, stderr, None, false)
            .map_err(CliError::with_graphical_limit_help)?;
    match artifact.output.payload {
        ArtifactPayload::Svg(svg) => Ok(collect(svg)),
        #[cfg(any(
            feature = "ascii",
            feature = "draw-list",
            feature = "png",
            feature = "jpeg",
            feature = "pdf"
        ))]
        ArtifactPayload::Bytes(_) => Err(CliError::InvalidOutput(
            "Rustdoc rendering requires an SVG artifact".to_string(),
        )),
    }
}

#[cfg(feature = "svg")]
fn execute_graphical_with_pipeline(
    prepared: &PreparedGraphicalRender,
    pipeline: &merman::svg::SvgPipeline,
    source: &str,
    control: &merman::OperationControl,
    stderr: &SharedWriter,
    chart: Option<u64>,
    #[cfg(feature = "markdown")] writes_document: bool,
) -> Result<ExecutedArtifact, CliError> {
    let mut permit = prepared
        .admission
        .acquire_initial_controlled(source.len(), control)?;
    let output = match &prepared.source {
        PreparedGraphicalSource::Mermaid(renderer) => {
            let Some(parsed) = renderer
                .renderer
                .prepare_presentation(source, control.clone())?
            else {
                return Err(CliError::NoDiagram);
            };
            let layout_weight = prepared
                .admission
                .layout_phase_dynamic_weight(source.len(), parsed.model_complexity())?;
            permit.reserve_phase(layout_weight, control)?;
            let mut svg = renderer.svg.clone();
            svg.pipeline = Some(pipeline.clone());
            let target = prepared.output.target(svg);
            let output = parsed.render(target)?;
            #[cfg(feature = "native-fonts")]
            if prepared.font_context.is_some() {
                crate::operation::checkpoint(control, merman::OperationPhase::Emit)?;
            }
            #[cfg(feature = "native-fonts")]
            if let Some(diagnostics) = match &output {
                merman::RenderOutput::Svg(Some(svg)) => svg.evidence().native_font_diagnostics(),
                merman::RenderOutput::Document(Some(document)) => {
                    document.evidence().native_font_diagnostics()
                }
                _ => None,
            } {
                if let Some(reason) = diagnostics.measurement_fallback_reason() {
                    crate::diagnostics::DiagnosticSink::new(
                        !prepared.warn_on_font_fallback,
                        stderr,
                    )
                    .info(format!(
                        "warning: using deterministic text measurement with native font painting ({}).",
                        merman::normalize_terminal_diagnostic(reason)
                    ));
                } else {
                    let sink = crate::diagnostics::DiagnosticSink::new(
                        prepared.quiet || !prepared.font_diagnostics,
                        stderr,
                    );
                    sink.info("native fonts: shared layout, wrapping, bounds and computed lengths use the selected font context; missing glyphs fall back to deterministic measurement; SVG fonts are not embedded");
                    let faces = diagnostics.selected_faces();
                    if !faces.is_empty() {
                        sink.info(format!(
                            "native measurement faces: {}; context {}",
                            merman::normalize_terminal_diagnostic(&faces.join(", ")),
                            diagnostics.identity()
                        ));
                    }
                }
            }
            #[cfg(any(
                feature = "png",
                feature = "jpeg",
                feature = "pdf",
                feature = "outlined-svg"
            ))]
            if let merman::RenderOutput::Document(Some(document)) = &output {
                report_native_math_fallback(
                    prepared.quiet,
                    pipeline.native_math_fallback_policy(),
                    document
                        .sealed_svg()
                        .finalization_report()
                        .native_math_fallback_count(),
                    stderr,
                );
                #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
                reserve_encoded_preparation(
                    prepared,
                    document.sealed_svg(),
                    false,
                    &mut permit,
                    control,
                )?;
            }
            match (&prepared.output, output) {
                #[cfg(feature = "draw-list")]
                (
                    PreparedGraphicalOutput::DrawListJson { .. },
                    merman::RenderOutput::DrawListJson(draw_list),
                ) => draw_list
                    .map(|json| MaterializedArtifact::bytes(json.into_bytes()))
                    .ok_or(CliError::NoDiagram),
                (PreparedGraphicalOutput::Svg, merman::RenderOutput::Svg(Some(svg))) => {
                    crate::theme::report_outcome(
                        svg.theme_outcome(),
                        prepared.quiet,
                        chart,
                        stderr,
                    );
                    report_fallback_css_residual(
                        prepared.quiet,
                        svg.admission()
                            .reasons()
                            .contains(&merman::TargetAdmissionReason::FallbackCssResidual),
                        stderr,
                    );
                    report_native_math_fallback(
                        prepared.quiet,
                        pipeline.native_math_fallback_policy(),
                        svg.native_math_fallback_count(),
                        stderr,
                    );
                    #[cfg(feature = "layout-shoal")]
                    let preview_frame =
                        match (&prepared.preview_frame_out, svg.shoal_layout_frame()) {
                            (Some(path), Some(frame)) => super::preview_frame::encode(frame)?
                                .map(|bytes| (path.clone(), bytes)),
                            _ => None,
                        };
                    let (svg, _) = svg.into_parts();
                    #[cfg(feature = "markdown")]
                    let metadata = svg_metadata_for_document(&svg, writes_document);
                    Ok(MaterializedArtifact {
                        payload: ArtifactPayload::Svg(svg),
                        #[cfg(feature = "layout-shoal")]
                        preview_frame,
                        #[cfg(feature = "markdown")]
                        title: metadata.0,
                        #[cfg(feature = "markdown")]
                        desc: metadata.1,
                    })
                }
                (PreparedGraphicalOutput::Svg, merman::RenderOutput::Svg(None)) => {
                    Err(CliError::NoDiagram)
                }
                #[cfg(feature = "outlined-svg")]
                (
                    PreparedGraphicalOutput::OutlinedSvg { options },
                    merman::RenderOutput::Document(Some(document)),
                ) => {
                    permit.reserve_phase(
                        prepared
                            .admission
                            .outlined_svg_weight(document.svg().len())?,
                        control,
                    )?;
                    let export = document.prepare_outlined_svg_export_with_output_limit(
                        options,
                        prepared.admission.encoded_output_limit(),
                        control.clone(),
                    )?;
                    let report = export.export_report();
                    report_fallback_css_residual(
                        prepared.quiet,
                        report.fallback_css_residual,
                        stderr,
                    );
                    report_export_font_resolution(prepared.quiet, report.fonts, stderr);
                    let output = export.encode()?;
                    crate::theme::report_outcome(
                        output.theme_outcome(),
                        prepared.quiet,
                        chart,
                        stderr,
                    );
                    #[cfg(feature = "layout-shoal")]
                    let preview_frame =
                        match (&prepared.preview_frame_out, document.shoal_layout_frame()) {
                            (Some(path), Some(frame)) => super::preview_frame::encode(frame)?
                                .map(|bytes| (path.clone(), bytes)),
                            _ => None,
                        };
                    let svg = output.into_svg();
                    #[cfg(feature = "markdown")]
                    let metadata = svg_metadata_for_document(&svg, writes_document);
                    Ok(MaterializedArtifact {
                        payload: ArtifactPayload::Svg(svg),
                        #[cfg(feature = "layout-shoal")]
                        preview_frame,
                        #[cfg(feature = "markdown")]
                        title: metadata.0,
                        #[cfg(feature = "markdown")]
                        desc: metadata.1,
                    })
                }
                #[cfg(feature = "outlined-svg")]
                (
                    PreparedGraphicalOutput::OutlinedSvg { .. },
                    merman::RenderOutput::Document(None),
                ) => Err(CliError::NoDiagram),
                #[cfg(feature = "png")]
                (
                    PreparedGraphicalOutput::Png { options },
                    merman::RenderOutput::Document(Some(document)),
                ) => {
                    let svg_bytes = document.svg().len();
                    #[cfg(feature = "markdown")]
                    let metadata = svg_metadata_for_document(document.svg(), writes_document);
                    let export = document
                        .prepare_png_export(options, control.clone())?
                        .with_encoded_output_limit(prepared.admission.encoded_output_limit());
                    let report = export.export_report();
                    let actual_weight = super::admission::actual_raster_weight(
                        report.raster(),
                        report.embedded_images(),
                        8,
                    )?;
                    let meta = EncodedExportMeta {
                        svg_bytes,
                        raw_svg: false,
                        actual_weight,
                        plan: EncodedExportPlan::Raster(report.raster()),
                        fonts: report.fonts(),
                        directional_filter_transform_residual: report
                            .directional_filter_transform_residual(),
                        implicit_viewport_clipping_residual: false,
                        fallback_css_residual: report.fallback_css_residual(),
                        #[cfg(feature = "markdown")]
                        metadata,
                    };
                    encode_export(prepared, &mut permit, control, stderr, meta, || {
                        let output = export.encode()?;
                        crate::theme::report_outcome(
                            output.theme_outcome(),
                            prepared.quiet,
                            chart,
                            stderr,
                        );
                        Ok(output.into_bytes())
                    })
                }
                #[cfg(feature = "png")]
                (PreparedGraphicalOutput::Png { .. }, merman::RenderOutput::Document(None)) => {
                    Err(CliError::NoDiagram)
                }
                #[cfg(feature = "jpeg")]
                (
                    PreparedGraphicalOutput::Jpeg { options },
                    merman::RenderOutput::Document(Some(document)),
                ) => {
                    let svg_bytes = document.svg().len();
                    #[cfg(feature = "markdown")]
                    let metadata = svg_metadata_for_document(document.svg(), writes_document);
                    let export = document
                        .prepare_jpeg_export(options, control.clone())?
                        .with_encoded_output_limit(prepared.admission.encoded_output_limit());
                    let report = export.export_report();
                    let actual_weight = super::admission::actual_raster_weight(
                        report.raster(),
                        report.embedded_images(),
                        10,
                    )?;
                    let meta = EncodedExportMeta {
                        svg_bytes,
                        raw_svg: false,
                        actual_weight,
                        plan: EncodedExportPlan::Raster(report.raster()),
                        fonts: report.fonts(),
                        directional_filter_transform_residual: report
                            .directional_filter_transform_residual(),
                        implicit_viewport_clipping_residual: false,
                        fallback_css_residual: report.fallback_css_residual(),
                        #[cfg(feature = "markdown")]
                        metadata,
                    };
                    encode_export(prepared, &mut permit, control, stderr, meta, || {
                        let output = export.encode()?;
                        crate::theme::report_outcome(
                            output.theme_outcome(),
                            prepared.quiet,
                            chart,
                            stderr,
                        );
                        Ok(output.into_bytes())
                    })
                }
                #[cfg(feature = "jpeg")]
                (PreparedGraphicalOutput::Jpeg { .. }, merman::RenderOutput::Document(None)) => {
                    Err(CliError::NoDiagram)
                }
                #[cfg(feature = "pdf")]
                (
                    PreparedGraphicalOutput::Pdf { options },
                    merman::RenderOutput::Document(Some(document)),
                ) => {
                    let svg_bytes = document.svg().len();
                    #[cfg(feature = "markdown")]
                    let metadata = svg_metadata_for_document(document.svg(), writes_document);
                    let export = document
                        .prepare_pdf_export(options, control.clone())?
                        .with_encoded_output_limit(prepared.admission.encoded_output_limit());
                    let report = export.export_report();
                    let actual_weight = super::admission::actual_pdf_weight(
                        report.filters(),
                        report.embedded_images(),
                    )?;
                    let meta = EncodedExportMeta {
                        svg_bytes,
                        raw_svg: false,
                        actual_weight,
                        plan: EncodedExportPlan::Pdf(report.filters()),
                        fonts: report.fonts(),
                        directional_filter_transform_residual: report
                            .directional_filter_transform_residual(),
                        implicit_viewport_clipping_residual: report
                            .implicit_viewport_clipping_residual(),
                        fallback_css_residual: report.fallback_css_residual(),
                        #[cfg(feature = "markdown")]
                        metadata,
                    };
                    encode_export(prepared, &mut permit, control, stderr, meta, || {
                        let output = export.encode()?;
                        crate::theme::report_outcome(
                            output.theme_outcome(),
                            prepared.quiet,
                            chart,
                            stderr,
                        );
                        Ok(output.into_bytes())
                    })
                }
                #[cfg(feature = "pdf")]
                (PreparedGraphicalOutput::Pdf { .. }, merman::RenderOutput::Document(None)) => {
                    Err(CliError::NoDiagram)
                }
                (_, _) => Err(CliError::InvalidOutput(
                    "typed renderer returned an unexpected output target".to_string(),
                )),
            }
        }
        #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
        PreparedGraphicalSource::RawSvg(raw) => {
            let session = raw
                .environment
                .begin_session_with_control(control.clone())
                .map_err(merman::RenderError::from)?;
            let svg = pipeline
                .process_resvg_compatible(source, &session)
                .map_err(merman::RenderError::from)?;
            reserve_encoded_preparation(prepared, &svg, true, &mut permit, control)?;
            execute_raw_svg(
                prepared,
                raw.fonts.as_ref(),
                svg,
                &mut permit,
                control,
                stderr,
            )
        }
    }?;
    let capacity = output.retained_capacity()?;
    permit.retain_output(capacity)?;
    Ok(ExecutedArtifact {
        output,
        _permit: permit,
    })
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
fn reserve_encoded_preparation(
    prepared: &PreparedGraphicalRender,
    svg: &merman::svg::ResvgCompatibleSvg,
    raw_svg: bool,
    permit: &mut super::admission::BackendPermit,
    control: &merman::OperationControl,
) -> Result<(), CliError> {
    let Some(image_limit) = prepared.output.encoded_image_limit() else {
        return Ok(());
    };
    let svg_bytes = svg.as_str().len();
    let admission = &prepared.admission;
    permit.reserve_phase(admission.post_svg_weight(svg_bytes, raw_svg)?, control)?;
    let data = merman::svg::export::plan_embedded_data_controlled(svg, image_limit, control)
        .map_err(merman::RenderError::from)?;
    permit.reserve_phase(
        admission.encoded_preparation_weight(svg_bytes, raw_svg, data)?,
        control,
    )
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
enum EncodedExportPlan {
    #[cfg(any(feature = "png", feature = "jpeg"))]
    Raster(merman::svg::export::RasterPlan),
    #[cfg(feature = "pdf")]
    Pdf(merman::svg::export::PdfFilterImagePlan),
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
struct EncodedExportMeta {
    svg_bytes: usize,
    raw_svg: bool,
    actual_weight: u64,
    plan: EncodedExportPlan,
    fonts: merman::svg::export::ExportFontPlan,
    directional_filter_transform_residual: bool,
    implicit_viewport_clipping_residual: bool,
    fallback_css_residual: bool,
    #[cfg(feature = "markdown")]
    metadata: (Option<String>, Option<String>),
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
fn encode_export(
    prepared: &PreparedGraphicalRender,
    permit: &mut super::admission::BackendPermit,
    control: &merman::OperationControl,
    stderr: &SharedWriter,
    meta: EncodedExportMeta,
    encode: impl FnOnce() -> Result<Vec<u8>, CliError>,
) -> Result<MaterializedArtifact, CliError> {
    let encode_weight = prepared.admission.encode_phase_dynamic_weight(
        meta.svg_bytes,
        meta.raw_svg,
        meta.actual_weight,
    )?;
    permit.reserve_phase(encode_weight, control)?;
    if meta.raw_svg {
        report_raw_svg_font_context(prepared, meta.fonts, stderr);
    }
    match meta.plan {
        #[cfg(any(feature = "png", feature = "jpeg"))]
        EncodedExportPlan::Raster(plan) => report_raster_plan(prepared.quiet, plan, stderr),
        #[cfg(feature = "pdf")]
        EncodedExportPlan::Pdf(plan) => report_pdf_filter_plan(prepared.quiet, plan, stderr),
    }
    report_export_font_resolution(prepared.quiet, meta.fonts, stderr);
    report_native_export_quality(
        prepared.quiet,
        meta.directional_filter_transform_residual,
        meta.implicit_viewport_clipping_residual,
        meta.fallback_css_residual,
        stderr,
    );
    let bytes = encode()?;
    Ok(MaterializedArtifact {
        payload: ArtifactPayload::Bytes(bytes),
        #[cfg(feature = "layout-shoal")]
        preview_frame: None,
        #[cfg(feature = "markdown")]
        title: meta.metadata.0,
        #[cfg(feature = "markdown")]
        desc: meta.metadata.1,
    })
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
fn execute_raw_svg(
    prepared: &PreparedGraphicalRender,
    fonts: Option<&PreparedRawSvgFonts>,
    svg: merman::svg::ResvgCompatibleSvg,
    permit: &mut super::admission::BackendPermit,
    control: &merman::OperationControl,
    stderr: &SharedWriter,
) -> Result<MaterializedArtifact, CliError> {
    let svg_bytes = svg.as_str().len();
    report_native_math_fallback(
        prepared.quiet,
        prepared.pipeline.native_math_fallback_policy(),
        svg.finalization_report().native_math_fallback_count(),
        stderr,
    );
    #[cfg(feature = "markdown")]
    let metadata = (None, None);
    match &prepared.output {
        #[cfg(feature = "draw-list")]
        PreparedGraphicalOutput::DrawListJson { .. } => Err(CliError::InvalidOutput(
            "DrawList JSON requires Mermaid input".to_owned(),
        )),
        PreparedGraphicalOutput::Svg => Err(CliError::InvalidOutput(
            "SVG output entered the encoded backend".to_string(),
        )),
        #[cfg(feature = "outlined-svg")]
        PreparedGraphicalOutput::OutlinedSvg { .. } => Err(CliError::InvalidOutput(
            "--svg-outlines requires Mermaid input".to_owned(),
        )),
        #[cfg(feature = "png")]
        PreparedGraphicalOutput::Png { options } => {
            let prepared_raster = prepare_raw_svg_raster(&svg, options, fonts, control)?
                .with_encoded_output_limit(prepared.admission.encoded_output_limit());
            let report =
                prepared_raster.report_for_output(merman::svg::export::RasterOutputKind::Png);
            let actual_weight = super::admission::actual_raster_weight(
                report.raster(),
                report.embedded_images(),
                8,
            )?;
            let meta = EncodedExportMeta {
                svg_bytes,
                raw_svg: true,
                actual_weight,
                plan: EncodedExportPlan::Raster(report.raster()),
                fonts: report.fonts(),
                directional_filter_transform_residual: report
                    .directional_filter_transform_residual(),
                implicit_viewport_clipping_residual: false,
                fallback_css_residual: report.fallback_css_residual(),
                #[cfg(feature = "markdown")]
                metadata,
            };
            encode_export(prepared, permit, control, stderr, meta, || {
                prepared_raster
                    .encode_png()
                    .map_err(|error| merman::RenderError::from(error).into())
            })
        }
        #[cfg(feature = "jpeg")]
        PreparedGraphicalOutput::Jpeg { options } => {
            let prepared_raster = prepare_raw_svg_raster(&svg, options, fonts, control)?
                .with_encoded_output_limit(prepared.admission.encoded_output_limit());
            let report =
                prepared_raster.report_for_output(merman::svg::export::RasterOutputKind::Jpeg);
            let actual_weight = super::admission::actual_raster_weight(
                report.raster(),
                report.embedded_images(),
                10,
            )?;
            let meta = EncodedExportMeta {
                svg_bytes,
                raw_svg: true,
                actual_weight,
                plan: EncodedExportPlan::Raster(report.raster()),
                fonts: report.fonts(),
                directional_filter_transform_residual: report
                    .directional_filter_transform_residual(),
                implicit_viewport_clipping_residual: false,
                fallback_css_residual: report.fallback_css_residual(),
                #[cfg(feature = "markdown")]
                metadata,
            };
            encode_export(prepared, permit, control, stderr, meta, || {
                prepared_raster
                    .encode_jpeg()
                    .map_err(|error| merman::RenderError::from(error).into())
            })
        }
        #[cfg(feature = "pdf")]
        PreparedGraphicalOutput::Pdf { options } => {
            use merman::svg::export;

            let prepared_pdf = match fonts {
                Some(fonts) => fonts.prepare_export(|load| {
                    export::prepare_pdf_with_font_loader_controlled(
                        &svg,
                        options,
                        control.clone(),
                        load,
                    )
                })?,
                None => export::prepare_pdf_controlled(&svg, options, control.clone())
                    .map_err(merman::RenderError::from)?,
            }
            .with_encoded_output_limit(prepared.admission.encoded_output_limit());
            let report = prepared_pdf.report();
            let actual_weight =
                super::admission::actual_pdf_weight(report.filters(), report.embedded_images())?;
            let meta = EncodedExportMeta {
                svg_bytes,
                raw_svg: true,
                actual_weight,
                plan: EncodedExportPlan::Pdf(report.filters()),
                fonts: report.fonts(),
                directional_filter_transform_residual: report
                    .directional_filter_transform_residual(),
                implicit_viewport_clipping_residual: report.implicit_viewport_clipping_residual(),
                fallback_css_residual: report.fallback_css_residual(),
                #[cfg(feature = "markdown")]
                metadata,
            };
            encode_export(prepared, permit, control, stderr, meta, || {
                prepared_pdf
                    .encode()
                    .map_err(|error| merman::RenderError::from(error).into())
            })
        }
    }
}

#[cfg(any(feature = "png", feature = "jpeg"))]
fn prepare_raw_svg_raster(
    svg: &merman::svg::ResvgCompatibleSvg,
    options: &merman::svg::export::RasterOptions,
    fonts: Option<&PreparedRawSvgFonts>,
    control: &merman::OperationControl,
) -> Result<merman::svg::export::PreparedRaster, CliError> {
    use merman::svg::export;

    match fonts {
        Some(fonts) => fonts.prepare_export(|load| {
            export::prepare_raster_with_font_loader_controlled(svg, options, control.clone(), load)
        }),
        None => export::prepare_raster_controlled(svg, options, control.clone())
            .map_err(|error| merman::RenderError::from(error).into()),
    }
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
fn report_raw_svg_font_context(
    prepared: &PreparedGraphicalRender,
    fonts: merman::svg::export::ExportFontPlan,
    stderr: &SharedWriter,
) {
    if fonts.source_mode() == merman::svg::export::ExportFontMode::NativeContext {
        crate::diagnostics::DiagnosticSink::new(
            prepared.quiet || !prepared.font_diagnostics,
            stderr,
        )
        .info("native fonts: raw SVG uses the selected font context for painting; geometry is unchanged");
    }
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
fn report_native_export_quality(
    quiet: bool,
    directional_filter_transform_residual: bool,
    implicit_viewport_clipping_residual: bool,
    fallback_css_residual: bool,
    stderr: &SharedWriter,
) {
    let diagnostics = crate::diagnostics::DiagnosticSink::new(quiet, stderr);
    if directional_filter_transform_residual {
        diagnostics.info("warning: native_directional_filter_transform_residual: a transform mixes the filter axes; directional offsets may differ");
    }
    if implicit_viewport_clipping_residual {
        diagnostics.info("warning: pdf_implicit_viewport_clipping_residual: the derived PDF viewport may clip painted content; specify an explicit SVG viewport to control clipping");
    }
    report_fallback_css_residual(quiet, fallback_css_residual, stderr);
}

#[cfg(feature = "svg")]
fn report_fallback_css_residual(quiet: bool, residual: bool, stderr: &SharedWriter) {
    if residual {
        crate::diagnostics::DiagnosticSink::new(quiet, stderr).info("warning: fallback_css_residual: backend CSS may differ for converted HTML labels; best-effort rendering may differ");
    }
}

#[cfg(feature = "svg")]
fn report_native_math_fallback(
    quiet: bool,
    policy: merman::svg::NativeMathFallbackPolicy,
    count: usize,
    stderr: &SharedWriter,
) {
    if count != 0 {
        let action = if policy == merman::svg::NativeMathFallbackPolicy::Drop {
            "dropped"
        } else {
            "rendered as source text"
        };
        let noun = if count == 1 {
            "occurrence"
        } else {
            "occurrences"
        };
        crate::diagnostics::DiagnosticSink::new(quiet, stderr).info(format!(
            "warning: native_math_fallback_residual: {count} unavailable math {noun} {action}",
        ));
    }
}

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
fn report_export_font_resolution(
    quiet: bool,
    fonts: merman::svg::export::ExportFontPlan,
    stderr: &SharedWriter,
) {
    if !quiet && (fonts.unresolved_font_request() || fonts.unresolved_glyph_fallback()) {
        let families = fonts
            .missing_font_families()
            .map(|family| format!("{:?}", merman::normalize_terminal_diagnostic(family)))
            .collect::<Vec<_>>()
            .join(", ");
        let characters = fonts
            .missing_characters()
            .map(|character| format!("U+{:04X}", u32::from(character)))
            .collect::<Vec<_>>()
            .join(", ");
        let mut details = String::new();
        if !families.is_empty() {
            details.push_str(&format!("; missing font families: {families}"));
        }
        if !characters.is_empty() {
            details.push_str(&format!("; missing characters: {characters}"));
        }
        crate::diagnostics::DiagnosticSink::new(quiet, stderr).info(format!(
            "warning: native export font resolution is incomplete: unresolved font request={}; \
             unresolved glyph fallback={}; .notdef glyphs={}{details}\n\
             help: some text may be missing from the output. Choose a font family that covers \
             the text or pass --font-file PATH for each required font.",
            fonts.unresolved_font_request(),
            fonts.unresolved_glyph_fallback(),
            fonts.notdef_glyph_count(),
        ));
    }
}

#[cfg(any(feature = "png", feature = "jpeg"))]
fn report_raster_plan(quiet: bool, plan: merman::svg::export::RasterPlan, stderr: &SharedWriter) {
    if plan.limited {
        crate::diagnostics::DiagnosticSink::new(quiet, stderr).info(format!(
            "Raster output was constrained from {:.0}x{:.0} to {}x{} pixels.\n\
             help: raise --raster-max-width, --raster-max-height, or --raster-max-pixels, or use --raster-unbounded for trusted input.",
            plan.requested_width_px, plan.requested_height_px, plan.width_px, plan.height_px
        ));
    }
}

#[cfg(feature = "pdf")]
fn report_pdf_filter_plan(
    quiet: bool,
    plan: merman::svg::export::PdfFilterImagePlan,
    stderr: &SharedWriter,
) {
    if plan.limited {
        crate::diagnostics::DiagnosticSink::new(quiet, stderr).info(format!(
            "PDF filter sampling was constrained from {} to {} retained image pixels (scale {:.3} -> {:.3}).\n\
             help: raise --pdf-max-filter-image-pixels or use --pdf-filter-images-unbounded for trusted input.",
            plan.requested_image_pixels,
            plan.effective_image_pixels,
            plan.requested_scale,
            plan.effective_scale
        ));
    }
}

enum ArtifactPayload {
    #[cfg(feature = "svg")]
    Svg(String),
    #[cfg(any(
        feature = "ascii",
        feature = "draw-list",
        feature = "png",
        feature = "jpeg",
        feature = "pdf"
    ))]
    Bytes(Vec<u8>),
}

impl ArtifactPayload {
    fn as_bytes(&self) -> &[u8] {
        match self {
            #[cfg(feature = "svg")]
            Self::Svg(svg) => svg.as_bytes(),
            #[cfg(any(
                feature = "ascii",
                feature = "draw-list",
                feature = "png",
                feature = "jpeg",
                feature = "pdf"
            ))]
            Self::Bytes(bytes) => bytes,
        }
    }
}

struct MaterializedArtifact {
    payload: ArtifactPayload,
    #[cfg(feature = "layout-shoal")]
    preview_frame: Option<(std::path::PathBuf, Vec<u8>)>,
    #[cfg(feature = "markdown")]
    title: Option<String>,
    #[cfg(feature = "markdown")]
    desc: Option<String>,
}

impl MaterializedArtifact {
    #[cfg(any(feature = "ascii", feature = "draw-list"))]
    fn bytes(bytes: Vec<u8>) -> Self {
        Self {
            payload: ArtifactPayload::Bytes(bytes),
            #[cfg(feature = "layout-shoal")]
            preview_frame: None,
            #[cfg(feature = "markdown")]
            title: None,
            #[cfg(feature = "markdown")]
            desc: None,
        }
    }

    #[cfg(feature = "svg")]
    fn retained_capacity(&self) -> Result<usize, CliError> {
        let capacity = match &self.payload {
            ArtifactPayload::Svg(svg) => svg.capacity(),
            #[cfg(any(
                feature = "ascii",
                feature = "draw-list",
                feature = "png",
                feature = "jpeg",
                feature = "pdf"
            ))]
            ArtifactPayload::Bytes(bytes) => bytes.capacity(),
        };
        #[cfg(feature = "layout-shoal")]
        if let Some((_, bytes)) = &self.preview_frame {
            return capacity.checked_add(bytes.capacity()).ok_or_else(|| {
                CliError::InvalidOutput("output buffer capacity overflow".to_string())
            });
        }
        Ok(capacity)
    }
}

pub(crate) struct ExecutedArtifact {
    output: MaterializedArtifact,
    _permit: super::admission::BackendPermit,
}

impl ExecutedArtifact {
    #[cfg(feature = "markdown")]
    pub(crate) fn stage_into(
        self,
        slot: merman_fs_tx::engine::StageSlot,
        staged_bytes: &std::sync::Mutex<CheckedBytes>,
        control: &merman::OperationControl,
    ) -> Result<ExecutedMetadata, CliError> {
        let payload = self.output.payload.as_bytes();
        let bytes = u64::try_from(payload.len())
            .map_err(|_| CliError::InvalidOutput("staged output size overflow".to_string()))?;
        staged_bytes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .try_add(bytes)?;
        crate::output::write_stage_slot_controlled(slot, payload, control)?;
        Ok(ExecutedMetadata {
            title: self.output.title,
            desc: self.output.desc,
        })
    }
}

#[cfg(feature = "markdown")]
pub(crate) struct ExecutedMetadata {
    pub(crate) title: Option<String>,
    pub(crate) desc: Option<String>,
}

#[cfg(all(
    test,
    feature = "draw-list",
    feature = "diagram-flowchart",
    feature = "layout-dagre"
))]
mod draw_list_tests {
    use super::*;
    use crate::invocation::{InvocationFacts, ResolvedInvocation};
    use clap::Parser;
    use std::io::{self, Cursor, Write};
    use std::path::Path;

    struct NoPublish;

    impl Write for NoPublish {
        fn write(&mut self, _bytes: &[u8]) -> io::Result<usize> {
            panic!("failed render tried to publish stdout");
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn prepare(args: &[&str], cwd: &Path) -> (PreparedWorkflow, RunContext) {
        let cli = crate::cli::Cli::try_parse_from(
            ["merman-cli", "render", "-", "--format", "draw-list-json"]
                .into_iter()
                .chain(args.iter().copied()),
        )
        .unwrap();
        let facts = InvocationFacts {
            cwd: Some(cwd.to_path_buf()),
            stdin_is_terminal: false,
            stdout_is_terminal: false,
            color: Default::default(),
        };
        let invocation = crate::invocation::resolve(cli, &facts).unwrap();
        let mut context = RunContext::for_test(
            Box::new(Cursor::new(
                b"---\nconfig:\n  layout: dagre\n  look: classic\n  htmlLabels: false\n  flowchart:\n    curve: linear\n---\nflowchart LR\nA --> B",
            )),
            SharedWriter::new(NoPublish),
            SharedWriter::new(io::sink()),
        );
        context.begin_operation(&invocation).unwrap();
        let (invocation, publications) = crate::output::preflight(invocation, cwd, &context)
            .unwrap()
            .into_parts();
        let ResolvedInvocation::Render(resolved) = invocation else {
            panic!("expected render invocation");
        };
        let prepared =
            super::super::prepare::prepare_render_for_native(*resolved, publications, &mut context)
                .unwrap();
        (prepared, context)
    }

    #[test]
    fn byte_limit_returns_the_structured_layout_json_error() {
        let temp = tempfile::tempdir().unwrap();
        let (prepared, mut context) = prepare(
            &["--resource-limit", "max_layout_json_bytes=1"],
            temp.path(),
        );
        let error = execute_render(prepared, &mut context).unwrap_err();
        let CliError::GraphicalResourceLimit { source: limit, .. } = error else {
            panic!("expected a structured resource error, got {error:?}");
        };
        assert_eq!(limit.id, "max_layout_json_bytes");
        assert_eq!(limit.maximum, 1);
        assert_eq!(limit.phase, "geometry_output");
    }

    #[test]
    fn cancellation_after_preparation_keeps_the_destination_intact() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("output.json");
        std::fs::write(&path, b"previous output").unwrap();
        for destination in ["-", "output.json"] {
            let (prepared, mut context) = prepare(&["-o", destination], temp.path());
            context.operation_control().cancel();
            let error = execute_render(prepared, &mut context).unwrap_err();
            assert_eq!(
                error
                    .as_cancelled()
                    .expect("structured cancellation")
                    .reason,
                merman::CancelReason::Requested
            );
            assert_eq!(std::fs::read(&path).unwrap(), b"previous output");
            assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 1);
        }
    }
}
