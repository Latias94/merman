use super::explain::Explanation;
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
                        let map_error =
                            |error| map_ascii_render_error(error, text.request.resources);
                        let parsed = text
                            .renderer
                            .parse_semantic(&single.source, single.control.clone())
                            .map_err(map_error)?
                            .ok_or(CliError::NoDiagram)?;
                        if let Some(label) = &text.explain_label {
                            let family = parsed
                                .family_id()
                                .map_or_else(|| parsed.diagram_type(), |id| id.as_str());
                            Explanation {
                                label: label.as_str(),
                                family,
                                compat: text.renderer.compatibility_policy().as_str(),
                                source: "family-default",
                                #[cfg(feature = "svg")]
                                requested_layout: None,
                                requested_profile: "n/a",
                            }
                            .emit(&context.stderr, "ascii", "n/a");
                        }
                        let output = parsed
                            .render(merman::RenderTarget::Ascii(text.request.clone()))
                            .map_err(map_error)?;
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
    .map_err(|error| error.with_render_help(prepared.cli_layout.as_deref(), source))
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
            let label = prepared.explain_label.as_deref().map(|label| match chart {
                Some(index) => format!("{label}#block-{index}"),
                None => label.to_owned(),
            });
            #[cfg(feature = "draw-list")]
            let label = match label {
                Some(label)
                    if matches!(
                        prepared.output,
                        PreparedGraphicalOutput::DrawListJson { .. }
                            | PreparedGraphicalOutput::DrawListBin { .. }
                    ) =>
                {
                    super::explain::report_plan(
                        renderer,
                        source,
                        &label,
                        prepared.cli_layout.as_deref(),
                        control,
                        stderr,
                    );
                    None
                }
                other => other,
            };
            let Some(parsed) = renderer
                .renderer
                .prepare_presentation(source, control.clone())?
            else {
                return Err(CliError::NoDiagram);
            };
            let mut explanation = label.as_deref().map(|label| {
                Explanation::graphical(
                    label,
                    &parsed,
                    source,
                    prepared.cli_layout.as_deref(),
                    Some(renderer.requested_svg_profile),
                    control,
                )
            });
            let layout_weight = prepared
                .admission
                .layout_phase_dynamic_weight(source.len(), parsed.model_complexity())
                .and_then(|weight| permit.reserve_phase(weight, control).map(|()| weight))
                .inspect_err(|_| {
                    if let Some(explanation) = &explanation {
                        explanation.emit(stderr, "n/a", "n/a");
                    }
                })?;
            let svg = renderer.svg.clone();
            let svg = if prepared.implicit_pipeline {
                svg.with_export_fallback_pipeline(pipeline.clone())
            } else {
                svg.with_pipeline(pipeline.clone())
            };
            let target = prepared.output.target(svg);
            #[cfg(any(
                feature = "png",
                feature = "jpeg",
                feature = "pdf",
                feature = "outlined-svg"
            ))]
            if prepared.output.encoded_image_limit().is_some() {
                let output = execute_encoded_mermaid(
                    EncodedMermaidExecution {
                        prepared,
                        pipeline,
                        layout_weight,
                        explanation: &mut explanation,
                        control,
                        stderr,
                        chart,
                        #[cfg(feature = "markdown")]
                        writes_document,
                    },
                    parsed,
                    target,
                    &mut permit,
                )
                .inspect_err(|error| {
                    if let Some(explanation) = explanation.take() {
                        explanation.failed(stderr, error, renderer, source, control);
                    }
                })?;
                return finish_graphical_output(output, permit);
            }
            let output = parsed
                .render(target)
                .map_err(CliError::from)
                .inspect_err(|error| {
                    if let Some(explanation) = explanation.take() {
                        explanation.failed(stderr, error, renderer, source, control);
                    }
                })?;
            if let Some(explanation) = explanation {
                if let merman::RenderOutput::Svg(Some(svg)) = &output {
                    let profile = match svg.output_profile() {
                        merman::svg::SvgOutputProfile::NativeCompact => "compact",
                        merman::svg::SvgOutputProfile::MermaidV12Parity => "parity",
                    };
                    explanation.rendered(stderr, svg.evidence().required_capabilities(), profile);
                } else {
                    explanation.emit(stderr, "n/a", "n/a");
                }
            }
            #[cfg(feature = "native-fonts")]
            if let merman::RenderOutput::Svg(Some(svg)) = &output {
                report_mermaid_fonts(prepared, svg.evidence(), control, stderr)?;
            }
            match (&prepared.output, output) {
                #[cfg(feature = "draw-list")]
                (
                    PreparedGraphicalOutput::DrawListJson { .. },
                    merman::RenderOutput::DrawListJson(draw_list),
                ) => draw_list
                    .map(|json| MaterializedArtifact::bytes(json.into_bytes()))
                    .ok_or(CliError::NoDiagram),
                #[cfg(feature = "draw-list")]
                (
                    PreparedGraphicalOutput::DrawListBin { .. },
                    merman::RenderOutput::DrawListBinary(draw_list),
                ) => draw_list
                    .map(MaterializedArtifact::bytes)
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
                        #[cfg(all(
                            test,
                            any(
                                feature = "png",
                                feature = "jpeg",
                                feature = "pdf",
                                feature = "outlined-svg"
                            )
                        ))]
                        tree_source: None,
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
                (_, _) => Err(CliError::InvalidOutput(
                    "typed renderer returned an unexpected output target".to_string(),
                )),
            }
        }
        #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
        PreparedGraphicalSource::RawSvg(raw) => {
            if let Some(label) = &prepared.explain_label {
                Explanation {
                    label,
                    family: "n/a",
                    compat: "n/a",
                    source: "n/a",
                    requested_layout: None,
                    requested_profile: "n/a",
                }
                .emit(stderr, "n/a", "n/a");
            }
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
    finish_graphical_output(output, permit)
}

#[cfg(feature = "svg")]
fn finish_graphical_output(
    output: MaterializedArtifact,
    mut permit: super::admission::BackendPermit,
) -> Result<ExecutedArtifact, CliError> {
    let capacity = output.retained_capacity()?;
    permit.retain_output(capacity)?;
    Ok(ExecutedArtifact {
        output,
        _permit: permit,
    })
}

#[cfg(feature = "native-fonts")]
fn report_mermaid_fonts(
    prepared: &PreparedGraphicalRender,
    evidence: &merman::RenderEvidence,
    control: &merman::OperationControl,
    stderr: &SharedWriter,
) -> Result<(), CliError> {
    if prepared.font_context.is_some() {
        crate::operation::checkpoint(control, merman::OperationPhase::Emit)?;
    }
    if let Some(diagnostics) = evidence.native_font_diagnostics() {
        if let Some(reason) = diagnostics.measurement_fallback_reason() {
            crate::diagnostics::DiagnosticSink::new(!prepared.warn_on_font_fallback, stderr).info(
                format!(
                    "warning: using deterministic text measurement with native font painting ({}).",
                    merman::normalize_terminal_diagnostic(reason)
                ),
            );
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
    Ok(())
}

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
#[derive(Clone, Copy)]
enum EncodedInputWeight {
    SealedSvg {
        bytes: usize,
        raw_svg: bool,
    },
    DirectPaint {
        layout_weight: u64,
        scene_bytes: u64,
    },
}

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
struct EncodedMermaidExecution<'a, 'label> {
    explanation: &'a mut Option<Explanation<'label>>,
    prepared: &'a PreparedGraphicalRender,
    pipeline: &'a merman::svg::SvgPipeline,
    layout_weight: u64,
    control: &'a merman::OperationControl,
    stderr: &'a SharedWriter,
    chart: Option<u64>,
    #[cfg(feature = "markdown")]
    writes_document: bool,
}

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
fn execute_encoded_mermaid(
    context: EncodedMermaidExecution<'_, '_>,
    parsed: merman::PresentationArtifact,
    target: merman::RenderTarget,
    permit: &mut super::admission::BackendPermit,
) -> Result<MaterializedArtifact, CliError> {
    use merman::ExportPreparationStage;
    let EncodedMermaidExecution {
        explanation,
        prepared,
        pipeline,
        layout_weight,
        control,
        stderr,
        chart,
        #[cfg(feature = "markdown")]
        writes_document,
    } = context;
    let mut retained = None;
    #[cfg(feature = "markdown")]
    let mut metadata = (None, None);
    let output = parsed.render_encoded_with_admission(
        target,
        prepared.admission.encoded_output_limit(),
        |stage| -> Result<(), CliError> {
            match stage {
                ExportPreparationStage::SealedSvg(document) => {
                    #[cfg(feature = "native-fonts")]
                    report_mermaid_fonts(prepared, document.evidence(), control, stderr)?;
                    report_native_math_fallback(
                        prepared.quiet,
                        pipeline.native_math_fallback_policy(),
                        document
                            .sealed_svg()
                            .finalization_report()
                            .native_math_fallback_count(),
                        stderr,
                    );
                    reserve_encoded_preparation(
                        prepared,
                        document.sealed_svg(),
                        false,
                        permit,
                        control,
                    )?;
                    #[cfg(feature = "markdown")]
                    {
                        metadata = svg_metadata_for_document(document.svg(), writes_document);
                    }
                    retained = Some(EncodedInputWeight::SealedSvg {
                        bytes: document.svg().len(),
                        raw_svg: false,
                    });
                }
                ExportPreparationStage::DirectPaint {
                    scene_bytes,
                    title,
                    description,
                    ..
                } => {
                    permit.reserve_phase(
                        prepared
                            .admission
                            .direct_preparation_weight(layout_weight, scene_bytes)?,
                        control,
                    )?;
                    #[cfg(feature = "markdown")]
                    if writes_document {
                        metadata = (title.map(str::to_owned), description.map(str::to_owned));
                    }
                    #[cfg(not(feature = "markdown"))]
                    let _ = (title, description);
                    retained = Some(EncodedInputWeight::DirectPaint {
                        layout_weight,
                        scene_bytes,
                    });
                }
                plan => admit_export_plan(
                    prepared,
                    permit,
                    control,
                    stderr,
                    retained.expect("backend preparation precedes encoding"),
                    plan,
                )?,
            }
            Ok(())
        },
    )?;
    let (payload, evidence, theme_outcome, tree_source) = match &output {
        #[cfg(feature = "png")]
        merman::RenderOutput::Png(Some(output)) => (
            None::<&str>,
            output.evidence(),
            output.theme_outcome(),
            output.export_report().tree_source,
        ),
        #[cfg(feature = "jpeg")]
        merman::RenderOutput::Jpeg(Some(output)) => (
            None::<&str>,
            output.evidence(),
            output.theme_outcome(),
            output.export_report().tree_source,
        ),
        #[cfg(feature = "pdf")]
        merman::RenderOutput::Pdf(Some(output)) => (
            None::<&str>,
            output.evidence(),
            output.theme_outcome(),
            output.export_report().tree_source,
        ),
        #[cfg(feature = "outlined-svg")]
        merman::RenderOutput::OutlinedSvg(Some(output)) => (
            Some(output.svg()),
            output.evidence(),
            output.theme_outcome(),
            output.export_report().tree_source,
        ),
        _ => {
            return Err(CliError::InvalidOutput(
                "typed renderer returned an unexpected encoded output".to_owned(),
            ));
        }
    };
    #[cfg(feature = "native-fonts")]
    if tree_source == merman::svg::export::ExportTreeSource::DirectPaint {
        report_mermaid_fonts(prepared, evidence, control, stderr)?;
    }
    if let Some(explanation) = explanation.take() {
        use merman::svg::export::ExportTreeSource;
        let profile = match tree_source {
            ExportTreeSource::DirectPaint => "compact",
            ExportTreeSource::SealedSvg => "parity",
        };
        explanation.rendered(stderr, evidence.required_capabilities(), profile);
    }
    crate::theme::report_outcome(theme_outcome, prepared.quiet, chart, stderr);
    #[cfg(feature = "markdown")]
    if let Some(svg) = payload {
        metadata = svg_metadata_for_document(svg, writes_document);
    }
    let _ = payload;
    #[cfg(feature = "layout-shoal")]
    let preview_frame = match (&prepared.preview_frame_out, &output) {
        #[cfg(feature = "outlined-svg")]
        (Some(path), merman::RenderOutput::OutlinedSvg(Some(output))) => output
            .shoal_layout_frame()
            .map(super::preview_frame::encode)
            .transpose()?
            .flatten()
            .map(|bytes| (path.clone(), bytes)),
        _ => None,
    };
    let payload = match output {
        #[cfg(feature = "png")]
        merman::RenderOutput::Png(Some(output)) => ArtifactPayload::Bytes(output.into_bytes()),
        #[cfg(feature = "jpeg")]
        merman::RenderOutput::Jpeg(Some(output)) => ArtifactPayload::Bytes(output.into_bytes()),
        #[cfg(feature = "pdf")]
        merman::RenderOutput::Pdf(Some(output)) => ArtifactPayload::Bytes(output.into_bytes()),
        #[cfg(feature = "outlined-svg")]
        merman::RenderOutput::OutlinedSvg(Some(output)) => ArtifactPayload::Svg(output.into_svg()),
        _ => unreachable!("encoded target was checked above"),
    };
    Ok(MaterializedArtifact {
        payload,
        #[cfg(all(
            test,
            any(
                feature = "png",
                feature = "jpeg",
                feature = "pdf",
                feature = "outlined-svg"
            )
        ))]
        tree_source: Some(tree_source),
        #[cfg(feature = "layout-shoal")]
        preview_frame,
        #[cfg(feature = "markdown")]
        title: metadata.0,
        #[cfg(feature = "markdown")]
        desc: metadata.1,
    })
}

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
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

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
fn admit_export_plan(
    prepared: &PreparedGraphicalRender,
    permit: &mut super::admission::BackendPermit,
    control: &merman::OperationControl,
    stderr: &SharedWriter,
    retained: EncodedInputWeight,
    plan: merman::ExportPreparationStage<'_>,
) -> Result<(), CliError> {
    use merman::ExportPreparationStage;
    let (actual_weight, fonts, directional, clipping, css) = match &plan {
        #[cfg(any(feature = "png", feature = "jpeg"))]
        ExportPreparationStage::Raster(report) => {
            let bytes_per_pixel = if report.output() == merman::svg::export::RasterOutputKind::Jpeg
            {
                10
            } else {
                8
            };
            (
                super::admission::actual_raster_weight(
                    report.raster(),
                    report.embedded_images(),
                    bytes_per_pixel,
                )?,
                report.fonts(),
                report.directional_filter_transform_residual(),
                false,
                report.fallback_css_residual(),
            )
        }
        #[cfg(feature = "pdf")]
        ExportPreparationStage::Pdf(report) => (
            super::admission::actual_pdf_weight(report.filters(), report.embedded_images())?,
            report.fonts(),
            report.directional_filter_transform_residual(),
            report.implicit_viewport_clipping_residual(),
            report.fallback_css_residual(),
        ),
        #[cfg(feature = "outlined-svg")]
        ExportPreparationStage::OutlinedSvg(report) => (
            super::admission::actual_outlined_svg_weight(report.embedded_images)?,
            report.fonts,
            false,
            false,
            report.fallback_css_residual,
        ),
        _ => {
            return Err(CliError::InvalidOutput(
                "backend returned no encoding plan".to_owned(),
            ));
        }
    };
    let encode_weight = match retained {
        EncodedInputWeight::SealedSvg { bytes, raw_svg } => prepared
            .admission
            .encode_phase_dynamic_weight(bytes, raw_svg, actual_weight)?,
        EncodedInputWeight::DirectPaint {
            layout_weight,
            scene_bytes,
        } => prepared
            .admission
            .direct_export_weight(layout_weight, scene_bytes, actual_weight)?,
    };
    permit.reserve_phase(encode_weight, control)?;
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    if matches!(
        retained,
        EncodedInputWeight::SealedSvg { raw_svg: true, .. }
    ) {
        report_raw_svg_font_context(prepared, fonts, stderr);
    }
    match plan {
        #[cfg(any(feature = "png", feature = "jpeg"))]
        ExportPreparationStage::Raster(report) => {
            report_raster_plan(prepared.quiet, report.raster(), stderr)
        }
        #[cfg(feature = "pdf")]
        ExportPreparationStage::Pdf(report) => {
            report_pdf_filter_plan(prepared.quiet, report.filters(), stderr)
        }
        _ => {}
    }
    report_export_font_resolution(prepared.quiet, fonts, stderr);
    report_native_export_quality(prepared.quiet, directional, clipping, css, stderr);
    Ok(())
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
    use merman::ExportPreparationStage;
    let retained = EncodedInputWeight::SealedSvg {
        bytes: svg_bytes,
        raw_svg: true,
    };
    let bytes = match &prepared.output {
        #[cfg(feature = "draw-list")]
        PreparedGraphicalOutput::DrawListJson { .. } => Err(CliError::InvalidOutput(
            "DrawList JSON requires Mermaid input".to_owned(),
        )),
        #[cfg(feature = "draw-list")]
        PreparedGraphicalOutput::DrawListBin { .. } => Err(CliError::InvalidOutput(
            "DrawList binary requires Mermaid input".to_owned(),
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
            admit_export_plan(
                prepared,
                permit,
                control,
                stderr,
                retained,
                ExportPreparationStage::Raster(report),
            )?;
            prepared_raster
                .encode_png()
                .map_err(merman::RenderError::from)
                .map_err(CliError::from)
        }
        #[cfg(feature = "jpeg")]
        PreparedGraphicalOutput::Jpeg { options } => {
            let prepared_raster = prepare_raw_svg_raster(&svg, options, fonts, control)?
                .with_encoded_output_limit(prepared.admission.encoded_output_limit());
            let report =
                prepared_raster.report_for_output(merman::svg::export::RasterOutputKind::Jpeg);
            admit_export_plan(
                prepared,
                permit,
                control,
                stderr,
                retained,
                ExportPreparationStage::Raster(report),
            )?;
            prepared_raster
                .encode_jpeg()
                .map_err(merman::RenderError::from)
                .map_err(CliError::from)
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
            admit_export_plan(
                prepared,
                permit,
                control,
                stderr,
                retained,
                ExportPreparationStage::Pdf(report),
            )?;
            prepared_pdf
                .encode()
                .map_err(merman::RenderError::from)
                .map_err(CliError::from)
        }
    }?;
    Ok(MaterializedArtifact {
        payload: ArtifactPayload::Bytes(bytes),
        #[cfg(test)]
        tree_source: Some(merman::svg::export::ExportTreeSource::SealedSvg),
        #[cfg(feature = "layout-shoal")]
        preview_frame: None,
        #[cfg(feature = "markdown")]
        title: None,
        #[cfg(feature = "markdown")]
        desc: None,
    })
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

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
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
    #[cfg(all(
        test,
        any(
            feature = "png",
            feature = "jpeg",
            feature = "pdf",
            feature = "outlined-svg"
        )
    ))]
    tree_source: Option<merman::svg::export::ExportTreeSource>,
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
            #[cfg(all(
                test,
                any(
                    feature = "png",
                    feature = "jpeg",
                    feature = "pdf",
                    feature = "outlined-svg"
                )
            ))]
            tree_source: None,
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
    feature = "diagram-sequence",
    feature = "diagram-sankey",
    feature = "diagram-mindmap",
    feature = "layout-dagre",
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg",
    feature = "markdown"
))]
mod profile_tests {
    use super::*;
    use crate::invocation::{InvocationFacts, ResolvedInvocation};
    use clap::Parser;
    use merman::svg::export::ExportTreeSource::{DirectPaint, SealedSvg};
    use std::io::{self, Cursor};
    use std::path::Path;

    const FLOWCHART: &str = "flowchart LR\nA[Plan] --> B[Ship]";
    const CLASSIC_FLOWCHART: &str = "---\nconfig:\n  layout: dagre\n  look: classic\n  htmlLabels: false\n  flowchart:\n    htmlLabels: false\n    curve: linear\n---\nflowchart LR\nA[Plan] --> B[Ship]";
    const SEQUENCE: &str = "---\nconfig:\n  look: classic\n  theme: default\n---\nsequenceDiagram\nClient->>Server: Send request";

    fn render(cwd: &Path, args: &[&str], source: &str) -> Result<MaterializedArtifact, CliError> {
        let cli =
            crate::cli::Cli::try_parse_from(["merman-cli"].into_iter().chain(args.iter().copied()))
                .unwrap();
        let facts = InvocationFacts {
            cwd: Some(cwd.to_path_buf()),
            stdin_is_terminal: false,
            stdout_is_terminal: false,
            color: Default::default(),
        };
        let invocation = crate::invocation::resolve(cli, &facts)?;
        let mut context = RunContext::for_test(
            Box::new(Cursor::new(source.as_bytes().to_vec())),
            SharedWriter::new(io::sink()),
            SharedWriter::new(io::sink()),
        );
        context.begin_operation(&invocation)?;
        let (invocation, publications) =
            crate::output::preflight(invocation, cwd, &context)?.into_parts();
        let single = match invocation {
            ResolvedInvocation::Render(resolved) => {
                super::super::prepare::prepare_render_for_native(
                    *resolved,
                    publications,
                    &mut context,
                )
            }
            ResolvedInvocation::Mmdc(resolved) => super::super::prepare::prepare_render_for_mmdc(
                *resolved,
                publications,
                &mut context,
            ),
            _ => panic!("expected a single render"),
        }?;
        let PreparedWorkflow::Single(single) = single else {
            panic!("expected one chart");
        };
        let PreparedSingleOutput::Graphical { renderer, .. } = single.output else {
            panic!("expected graphical output");
        };
        Ok(execute_graphical(
            &renderer,
            &single.source,
            &single.control,
            &context.stderr,
            None,
            true,
        )?
        .output)
    }

    #[test]
    fn auto_and_compact_admit_direct_paint_for_all_encoded_formats() {
        let cwd = tempfile::tempdir().unwrap();
        for (option, flowchart) in [("auto", FLOWCHART), ("compact", CLASSIC_FLOWCHART)] {
            for source in [flowchart, SEQUENCE] {
                for (format, signature) in [
                    ("png", b"\x89PNG".as_slice()),
                    ("jpg", b"\xff\xd8"),
                    ("pdf", b"%PDF-"),
                    ("svg", b"<svg"),
                ] {
                    let mut args = vec![
                        "render",
                        "-",
                        "-f",
                        format,
                        "--svg-profile",
                        option,
                        "--background",
                        "#fff",
                    ];
                    if format == "svg" {
                        args.push("--svg-outlines");
                    }
                    let artifact = render(cwd.path(), &args, source).unwrap();
                    assert_eq!(
                        artifact.tree_source,
                        Some(DirectPaint),
                        "{args:?}, {source}"
                    );
                    assert!(artifact.payload.as_bytes().starts_with(signature));
                }
            }
        }
    }

    #[test]
    fn explicit_svg_pipeline_and_ineligible_scenes_use_sealed_svg() {
        let cwd = tempfile::tempdir().unwrap();
        let config = cwd.path().join("theme.json");
        std::fs::write(&config, r#"{"themeCSS":".node rect { fill: red; }"}"#).unwrap();
        let css = cwd.path().join("diagram.css");
        std::fs::write(&css, ".node rect { fill: blue; }").unwrap();
        let html = CLASSIC_FLOWCHART.replace("htmlLabels: false", "htmlLabels: true");
        for (source, overrides) in [
            (CLASSIC_FLOWCHART, vec!["--svg-profile", "parity"]),
            (
                "---\nconfig:\n  sankey:\n    linkColor: gradient\n---\nsankey-beta\nA,B,10",
                vec!["--svg-profile", "auto"],
            ),
            (
                "---\nconfig:\n  sankey:\n    linkColor: gradient\n---\nsankey-beta\nA,B,10",
                vec!["--svg-profile", "compact"],
            ),
            (html.as_str(), vec!["--svg-profile", "auto"]),
            (
                CLASSIC_FLOWCHART,
                vec!["--svg-profile", "auto", "-c", config.to_str().unwrap()],
            ),
            (
                CLASSIC_FLOWCHART,
                vec!["--svg-profile", "auto", "--css-file", css.to_str().unwrap()],
            ),
            (
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="12"><rect width="12" height="12"/></svg>"#,
                vec!["--input-kind", "svg", "--svg-profile", "auto"],
            ),
        ] {
            let args = ["render", "-", "-f", "png", "--background", "#fff"];
            let options: Vec<_> = args.into_iter().chain(overrides).collect();
            let artifact = render(cwd.path(), &options, source).unwrap();
            assert_eq!(
                artifact.tree_source,
                Some(SealedSvg),
                "{options:?}, {source}"
            );
        }
        for extra in [
            vec![],
            vec!["--background", "transparent"],
            vec!["--background", "#fff", "--svg-pipeline", "resvg-safe"],
        ] {
            let args = ["render", "-", "--svg-outlines", "--svg-profile", "auto"];
            let options: Vec<_> = args.into_iter().chain(extra).collect();
            let artifact = render(cwd.path(), &options, CLASSIC_FLOWCHART).unwrap();
            assert_eq!(artifact.tree_source, Some(SealedSvg), "{options:?}");
        }
    }

    #[test]
    fn direct_paint_and_outlining_preserve_document_accessibility_metadata() {
        let cwd = tempfile::tempdir().unwrap();
        let source = format!(
            "{SEQUENCE}\naccTitle: Deployment overview\naccDescr: The client calls the server"
        );
        for format in ["png", "svg"] {
            let mut args = vec![
                "render",
                "-",
                "-f",
                format,
                "--fast",
                "--background",
                "#fff",
            ];
            if format == "svg" {
                args.push("--svg-outlines");
            }
            let artifact = render(cwd.path(), &args, &source).unwrap();
            assert_eq!(artifact.tree_source, Some(DirectPaint));
            assert_eq!(artifact.title.as_deref(), Some("Deployment overview"));
            assert_eq!(
                artifact.desc.as_deref(),
                Some("The client calls the server")
            );
        }
    }

    #[test]
    fn mmdc_auto_fallback_retains_full_svg_generation() {
        let cwd = tempfile::tempdir().unwrap();
        let source = CLASSIC_FLOWCHART
            .replace("look: classic", "look: classic\n  theme: redux-color")
            .replace("htmlLabels: false", "htmlLabels: true");
        let options = ["mmdc", "-i", "-", "-e", "png", "-o", "-"];
        for extra in [vec![], vec!["--svg-profile", "auto"]] {
            let mut args: Vec<_> = options.into_iter().chain(extra).collect();
            let output = render(cwd.path(), &args, &source).unwrap();
            assert_eq!(output.tree_source, Some(SealedSvg));
            args.extend(["--resource-limit", "max_svg_bytes=18000"]);
            let error = render(cwd.path(), &args, &source)
                .err()
                .expect("full SVG exceeds this ceiling");
            assert!(error.to_string().contains("max_svg_bytes"), "{error}");
        }
    }

    #[test]
    fn mmdc_fast_uses_the_default_opaque_matte_for_direct_paint() {
        let cwd = tempfile::tempdir().unwrap();
        let opts = ["mmdc", "-i", "-", "-e", "png", "-o", "-"];
        let parity_args: Vec<_> = opts
            .into_iter()
            .chain(["--svg-profile", "parity"])
            .collect();
        let parity = render(cwd.path(), &parity_args, FLOWCHART).unwrap();
        assert_eq!(
            render(cwd.path(), &opts, FLOWCHART).unwrap().tree_source,
            Some(DirectPaint)
        );
        assert_eq!(parity.tree_source, Some(SealedSvg));

        let args: Vec<_> = opts.into_iter().chain(["--fast"]).collect();
        let fast = render(cwd.path(), &args, FLOWCHART).unwrap();
        assert_eq!(fast.tree_source, Some(DirectPaint));
        let mut png = png::Decoder::new(Cursor::new(fast.payload.as_bytes()))
            .read_info()
            .unwrap();
        let mut pixels = vec![0; png.output_buffer_size().unwrap()];
        png.next_frame(&mut pixels).unwrap();
        assert_eq!(&pixels[..4], &[255; 4]);
    }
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

    #[test]
    fn draw_list_bin_rejects_terminal_stdout() {
        let temp = tempfile::tempdir().unwrap();
        let cli = crate::cli::Cli::try_parse_from([
            "merman-cli",
            "render",
            "-",
            "--format",
            "draw-list-bin",
        ])
        .unwrap();
        let facts = InvocationFacts {
            cwd: Some(temp.path().to_path_buf()),
            stdin_is_terminal: false,
            stdout_is_terminal: true,
            color: Default::default(),
        };
        let error = crate::invocation::resolve(cli, &facts).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("cannot write binary mdlb output to a terminal"),
            "{error}"
        );
    }
}
