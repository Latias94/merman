use super::admission::BackendAdmission;
#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
use super::fonts::PreparedRawSvgFonts;
#[cfg(feature = "native-fonts")]
use super::fonts::{load_cli_font_context, native_font_options};
#[cfg(feature = "icons")]
use super::icons::load_icon_registry;
#[cfg(feature = "svg")]
use super::svg_pipeline::svg_output_pipeline;
#[cfg(feature = "markdown")]
use crate::batch::{BatchDialect, PreparedBatch};
#[cfg(feature = "svg")]
use crate::cli::SvgPipelineKind;
use crate::error::CliError;
use crate::input::InputLimit;
#[cfg(feature = "markdown")]
use crate::invocation::ResolvedBatchRender;
#[cfg(feature = "native-fonts")]
use crate::invocation::ResolvedFontContext;
#[cfg(feature = "svg")]
use crate::invocation::ResolvedMmdcRender;
use crate::invocation::{
    ResolvedDestination, ResolvedOutput, ResolvedRenderCommon, ResolvedSingleRender,
};
use crate::io::read_input_controlled;
#[cfg(feature = "svg")]
use crate::io::{read_named_text_file_controlled, read_optional_text_file_controlled};
use crate::output::PublicationGuards;
use crate::resources::ResolvedResourcePolicy;
use crate::runtime::SharedWriter;
use merman::OperationControl;
#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
use merman::svg::RenderEnvironment;
#[cfg(feature = "svg")]
use merman::svg::SvgPipeline;
use std::io::Read;
use std::path::Path;

#[cfg(feature = "pdf")]
const MMDC_DEFAULT_PDF_WIDTH_PT: f32 = 612.0;
#[cfg(feature = "pdf")]
const MMDC_DEFAULT_PDF_HEIGHT_PT: f32 = 792.0;

pub(crate) enum PreparedWorkflow {
    Single(Box<PreparedSingleRender>),
    #[cfg(feature = "markdown")]
    Markdown(Box<PreparedBatch>),
}

pub(crate) struct PreparedSingleRender {
    pub(super) source: String,
    pub(super) control: OperationControl,
    pub(super) output: PreparedSingleOutput,
    pub(super) publications: PublicationGuards,
}

#[cfg(feature = "ascii")]
pub(super) struct PreparedTextRender {
    pub(super) explain_label: Option<String>,
    pub(super) destination: ResolvedDestination,
    pub(super) renderer: Box<merman::Renderer>,
    pub(super) request: merman::AsciiRequest,
    pub(super) report: bool,
    pub(super) admission: BackendAdmission,
}

pub(super) enum PreparedSingleOutput {
    #[cfg(feature = "ascii")]
    Text(Box<PreparedTextRender>),
    #[cfg(feature = "svg")]
    Graphical {
        destination: ResolvedDestination,
        renderer: Box<PreparedGraphicalRender>,
    },
}

#[cfg(feature = "svg")]
pub(crate) struct PreparedGraphicalRender {
    pub(super) explain_label: Option<String>,
    pub(super) source: PreparedGraphicalSource,
    pub(super) pipeline: SvgPipeline,
    pub(super) implicit_pipeline: bool,
    pub(super) cli_layout: Option<String>,
    pub(super) output: PreparedGraphicalOutput,
    pub(super) admission: BackendAdmission,
    pub(super) quiet: bool,
    #[cfg(feature = "layout-shoal")]
    pub(super) preview_frame_out: Option<std::path::PathBuf>,
    #[cfg(feature = "native-fonts")]
    pub(super) font_context: Option<merman::svg::export::NativeFontContext>,
    #[cfg(feature = "native-fonts")]
    pub(super) font_diagnostics: bool,
    #[cfg(feature = "native-fonts")]
    pub(super) warn_on_font_fallback: bool,
}

#[cfg(feature = "rustdoc")]
pub(crate) struct PreparedRustdocRenderers {
    pub(crate) light: PreparedGraphicalRender,
    pub(crate) dark: PreparedGraphicalRender,
}

#[cfg(feature = "svg")]
pub(super) enum PreparedGraphicalSource {
    Mermaid(Box<crate::config::ConfiguredRenderer>),
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    RawSvg(Box<PreparedRawSvg>),
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
pub(super) struct PreparedRawSvg {
    pub(super) environment: RenderEnvironment,
    pub(super) fonts: Option<PreparedRawSvgFonts>,
}

#[cfg(feature = "svg")]
#[derive(Clone)]
pub(super) enum PreparedGraphicalOutput {
    Svg,
    #[cfg(feature = "draw-list")]
    DrawListJson {
        expand_markers: bool,
    },
    #[cfg(feature = "draw-list")]
    DrawListBin {
        expand_markers: bool,
    },
    #[cfg(feature = "outlined-svg")]
    OutlinedSvg {
        options: Box<merman::svg::export::OutlinedSvgOptions>,
    },
    #[cfg(feature = "png")]
    Png {
        options: Box<merman::svg::export::RasterOptions>,
    },
    #[cfg(feature = "jpeg")]
    Jpeg {
        options: Box<merman::svg::export::RasterOptions>,
    },
    #[cfg(feature = "pdf")]
    Pdf {
        options: Box<merman::svg::export::PdfOptions>,
    },
}

#[cfg(feature = "svg")]
impl PreparedGraphicalOutput {
    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "outlined-svg"
    ))]
    pub(super) fn encoded_image_limit(&self) -> Option<merman::svg::export::EmbeddedImageLimit> {
        match self {
            Self::Svg => None,
            #[cfg(feature = "draw-list")]
            Self::DrawListJson { .. } | Self::DrawListBin { .. } => None,
            #[cfg(feature = "outlined-svg")]
            Self::OutlinedSvg { options } => Some(options.embedded_image_limit),
            #[cfg(feature = "png")]
            Self::Png { options } => Some(options.embedded_image_limit),
            #[cfg(feature = "jpeg")]
            Self::Jpeg { options } => Some(options.embedded_image_limit),
            #[cfg(feature = "pdf")]
            Self::Pdf { options } => Some(options.embedded_image_limit),
        }
    }

    pub(super) fn target(&self, svg: merman::SvgRequest) -> merman::RenderTarget {
        match self {
            Self::Svg => merman::RenderTarget::Svg(svg),
            #[cfg(feature = "draw-list")]
            Self::DrawListJson { expand_markers } => merman::RenderTarget::DrawListJson(
                merman::DrawListRequest::from(svg.with_output_profile(Default::default()))
                    .with_expand_markers(*expand_markers),
            ),
            #[cfg(feature = "draw-list")]
            Self::DrawListBin { expand_markers } => merman::RenderTarget::DrawListBinary(
                merman::DrawListRequest::from(svg.with_output_profile(Default::default()))
                    .with_expand_markers(*expand_markers),
            ),
            #[cfg(feature = "outlined-svg")]
            Self::OutlinedSvg { options } => {
                merman::RenderTarget::OutlinedSvg(merman::OutlinedSvgRequest {
                    svg,
                    options: (**options).clone(),
                })
            }
            #[cfg(feature = "png")]
            Self::Png { options } => merman::RenderTarget::Png(merman::PngRequest {
                svg,
                options: (**options).clone(),
            }),
            #[cfg(feature = "jpeg")]
            Self::Jpeg { options } => merman::RenderTarget::Jpeg(merman::JpegRequest {
                svg,
                options: (**options).clone(),
            }),
            #[cfg(feature = "pdf")]
            Self::Pdf { options } => merman::RenderTarget::Pdf(merman::PdfRequest {
                svg,
                options: (**options).clone(),
            }),
        }
    }
}

pub(crate) fn prepare_render_for_native(
    resolved: ResolvedSingleRender,
    publications: PublicationGuards,
    context: &mut crate::runtime::RunContext,
) -> Result<PreparedWorkflow, CliError> {
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    let raw_svg = matches!(resolved.input_kind, crate::cli::RenderInputKind::Svg);
    #[cfg(not(any(feature = "png", feature = "jpeg", feature = "pdf")))]
    let raw_svg = false;
    let control = context.operation_control().clone();
    let native_theme =
        crate::theme::prepare(&resolved.common.theme, context.stdin.as_mut(), &control)?;
    let limit = render_input_limit(raw_svg, &resolved.common.resources);
    let source = read_resolved_input(
        &resolved.input,
        true,
        limit,
        context.stdin.as_mut(),
        &context.stderr,
        &control,
    )?;
    prepare_single(
        SinglePreparation {
            source,
            raw_svg,
            output: resolved.output,
            common: resolved.common,
            native_theme,
            publications,
            control,
            mmdc_compat: false,
        },
        &mut context.network,
    )
    .map(|render| PreparedWorkflow::Single(Box::new(render)))
}

#[cfg(feature = "markdown")]
pub(crate) fn prepare_render_for_batch(
    resolved: ResolvedBatchRender,
    publications: PublicationGuards,
    context: &mut crate::runtime::RunContext,
) -> Result<PreparedWorkflow, CliError> {
    let control = context.operation_control().clone();
    let native_theme =
        crate::theme::prepare(&resolved.common.theme, context.stdin.as_mut(), &control)?;
    let source = read_resolved_input(
        &resolved.input,
        true,
        InputLimit::new(
            crate::resources::CliResourceLimitId::MaxMarkdownDocumentBytes.as_str(),
            resolved.common.resources.files().markdown_document_bytes,
        ),
        context.stdin.as_mut(),
        &context.stderr,
        &control,
    )?;
    let output_path = resolved
        .output
        .destination()
        .file()
        .expect("native batch normalization always selects a file target")
        .to_path_buf();
    let quiet = resolved.common.quiet;
    Ok(PreparedWorkflow::Markdown(Box::new(PreparedBatch {
        dialect: BatchDialect::NativeBatchV1,
        source,
        link_relocation: resolved.link_relocation,
        output: resolved.output,
        common: resolved.common,
        native_theme,
        output_path,
        transaction_root: resolved.output_root.clone(),
        artefacts: Some(resolved.output_root),
        publications,
        control,
        #[cfg(feature = "parallel-markdown")]
        jobs: resolved.jobs,
        quiet,
    })))
}

#[cfg(feature = "svg")]
pub(crate) fn prepare_render_for_mmdc(
    resolved: ResolvedMmdcRender,
    publications: PublicationGuards,
    context: &mut crate::runtime::RunContext,
) -> Result<PreparedWorkflow, CliError> {
    let control = context.operation_control().clone();
    validate_puppeteer_config_file(
        resolved.compatibility.puppeteer_config_file.as_deref(),
        resolved.common.resources.files().puppeteer_config_bytes,
        &control,
    )?;

    #[cfg(feature = "markdown")]
    if matches!(
        resolved.workflow,
        crate::invocation::ResolvedWorkflow::MarkdownBatch
    ) {
        return prepare_mmdc_markdown(
            resolved,
            publications,
            control,
            context.stdin.as_mut(),
            &context.stderr,
        );
    }

    let source = read_mmdc_input(
        &resolved,
        InputLimit::new(
            merman::model::resources::InputResourceLimitId::MaxSourceBytes.as_str(),
            resolved
                .common
                .resources
                .input_policy()
                .value(merman::model::resources::InputResourceLimitId::MaxSourceBytes),
        ),
        context.stdin.as_mut(),
        &context.stderr,
        &control,
    )?;
    prepare_single(
        SinglePreparation {
            source,
            raw_svg: false,
            output: resolved.output,
            common: resolved.common,
            native_theme: None,
            publications,
            control,
            mmdc_compat: true,
        },
        &mut context.network,
    )
    .map(|render| PreparedWorkflow::Single(Box::new(render)))
}

#[cfg(feature = "svg")]
fn validate_puppeteer_config_file(
    path: Option<&Path>,
    max_bytes: Option<usize>,
    control: &OperationControl,
) -> Result<(), CliError> {
    let Some(path) = path else {
        return Ok(());
    };
    let text = read_named_text_file_controlled(
        path,
        "Puppeteer configuration file",
        InputLimit::new(
            crate::resources::CliResourceLimitId::MaxPuppeteerConfigBytes.as_str(),
            max_bytes,
        ),
        control,
    )?;
    let _: serde_json::Value = serde_json::from_str(&text).map_err(|error| {
        CliError::InvalidInput(format!(
            "JSON error while parsing Puppeteer configuration file {}: {error}",
            crate::error::safe_path(path)
        ))
    })?;
    Ok(())
}

#[cfg(all(feature = "svg", feature = "markdown"))]
fn prepare_mmdc_markdown(
    resolved: ResolvedMmdcRender,
    publications: PublicationGuards,
    control: OperationControl,
    stdin: &mut dyn Read,
    stderr: &SharedWriter,
) -> Result<PreparedWorkflow, CliError> {
    let source = read_mmdc_input(
        &resolved,
        InputLimit::new(
            crate::resources::CliResourceLimitId::MaxMarkdownDocumentBytes.as_str(),
            resolved.common.resources.files().markdown_document_bytes,
        ),
        stdin,
        stderr,
        &control,
    )?;
    let output_path = resolved
        .output
        .destination()
        .file()
        .expect("mmdc Markdown normalization rejects stdout")
        .to_path_buf();
    let transaction_root = output_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let quiet = resolved.common.quiet;

    Ok(PreparedWorkflow::Markdown(Box::new(PreparedBatch {
        dialect: BatchDialect::Mmdc11_16_0,
        source,
        link_relocation: None,
        output: resolved.output,
        common: resolved.common,
        native_theme: None,
        output_path,
        transaction_root,
        artefacts: resolved.compatibility.artefacts,
        publications,
        control,
        #[cfg(feature = "parallel-markdown")]
        jobs: resolved.jobs,
        quiet,
    })))
}

struct SinglePreparation {
    source: String,
    raw_svg: bool,
    output: ResolvedOutput,
    common: ResolvedRenderCommon,
    native_theme: Option<merman::theme::ThemeSelection>,
    publications: PublicationGuards,
    control: OperationControl,
    mmdc_compat: bool,
}

fn prepare_single(
    request: SinglePreparation,
    network: &mut crate::runtime::NetworkService,
) -> Result<PreparedSingleRender, CliError> {
    let SinglePreparation {
        source,
        raw_svg,
        output,
        common,
        native_theme,
        publications,
        control,
        mmdc_compat,
    } = request;
    #[cfg(not(feature = "svg"))]
    let _ = (raw_svg, mmdc_compat, network);
    crate::operation::checkpoint(&control, merman::OperationPhase::Admission)?;
    match output {
        #[cfg(feature = "ascii")]
        ResolvedOutput::Text(text) => {
            let crate::invocation::ResolvedTextOutput {
                destination,
                options,
                resources: legacy_resources,
                viewport,
                report,
            } = *text;
            let mut resources = common.resources.ascii_policy();
            for (id, value) in legacy_resources.explicit_overrides() {
                if resources.explicit_override(id).is_some() {
                    return Err(CliError::InvalidInput(format!(
                        "resource limit `{}` was specified by both --resource-limit and a legacy ASCII option",
                        id.as_str()
                    )));
                }
                resources.apply_limit(id, value).map_err(|error| {
                    CliError::InvalidInput(format!("invalid ASCII resource limit: {error}"))
                })?;
            }
            let admission = BackendAdmission::for_text(&common.resources, resources)?;
            let renderer = crate::config::ascii_renderer_for_resolved(
                &common.parse,
                &common.resources,
                &control,
            )?;
            let mut request = merman::AsciiRequest {
                options,
                resources,
                viewport,
                ..Default::default()
            };
            if let Some(theme) = native_theme {
                request = request.with_native_theme(theme);
            }
            Ok(PreparedSingleRender {
                source,
                control,
                output: PreparedSingleOutput::Text(Box::new(PreparedTextRender {
                    explain_label: common.explain_label,
                    destination,
                    renderer: Box::new(renderer),
                    request,
                    report,
                    admission,
                })),
                publications,
            })
        }
        #[cfg(feature = "svg")]
        graphical => {
            let (destination, renderer) = prepare_graphical_output(
                graphical,
                common,
                native_theme,
                raw_svg,
                mmdc_compat,
                &control,
                network,
            )?;
            Ok(PreparedSingleRender {
                source,
                control,
                output: PreparedSingleOutput::Graphical {
                    destination,
                    renderer: Box::new(renderer),
                },
                publications,
            })
        }
    }
}

#[cfg(feature = "svg")]
pub(crate) fn prepare_graphical_output(
    output: ResolvedOutput,
    common: ResolvedRenderCommon,
    native_theme: Option<merman::theme::ThemeSelection>,
    raw_svg: bool,
    mmdc_compat: bool,
    control: &OperationControl,
    network: &mut crate::runtime::NetworkService,
) -> Result<(ResolvedDestination, PreparedGraphicalRender), CliError> {
    #[cfg(not(feature = "icons"))]
    let _ = network;
    let output_background = if mmdc_compat {
        common.mmdc_background.clone()
    } else if raw_svg {
        common.theme.background.map(|color| {
            if color.channels()[3] == 0 {
                "transparent".to_owned()
            } else {
                color.to_string()
            }
        })
    } else {
        None
    };
    let css = read_optional_text_file_controlled(
        common.css_file.as_deref(),
        "CSS file",
        InputLimit::new(
            crate::resources::CliResourceLimitId::MaxCssBytes.as_str(),
            common.resources.files().css_bytes,
        ),
        control,
    )?;
    let (destination, output, pipeline_kind) = match output {
        ResolvedOutput::Svg {
            destination,
            pipeline,
        } => (
            destination,
            PreparedGraphicalOutput::Svg,
            pipeline.unwrap_or(SvgPipelineKind::Parity),
        ),
        #[cfg(feature = "draw-list")]
        ResolvedOutput::DrawListJson {
            destination,
            expand_markers,
        } => (
            destination,
            PreparedGraphicalOutput::DrawListJson { expand_markers },
            SvgPipelineKind::Parity,
        ),
        #[cfg(feature = "draw-list")]
        ResolvedOutput::DrawListBin {
            destination,
            expand_markers,
        } => (
            destination,
            PreparedGraphicalOutput::DrawListBin { expand_markers },
            SvgPipelineKind::Parity,
        ),
        #[cfg(feature = "outlined-svg")]
        ResolvedOutput::OutlinedSvg { destination } => (
            destination,
            PreparedGraphicalOutput::OutlinedSvg {
                options: Box::new(merman::svg::export::OutlinedSvgOptions {
                    matte: output_background.clone(),
                    conversion_limits: conversion_limits(&common.resources),
                    embedded_image_limit: if common.resources.profile()
                        == merman::model::resources::ResourceProfile::UnboundedForTrustedInput
                    {
                        merman::svg::export::EmbeddedImageLimit::unbounded()
                    } else {
                        merman::svg::export::EmbeddedImageLimit::default()
                    },
                    ..Default::default()
                }),
            },
            SvgPipelineKind::ResvgSafe,
        ),
        #[cfg(feature = "ascii")]
        ResolvedOutput::Text(_) => {
            return Err(CliError::InvalidInput(
                "text output cannot enter the SVG renderer".to_string(),
            ));
        }
        #[cfg(feature = "png")]
        ResolvedOutput::Png {
            destination,
            raster,
            embedded_images,
        } => (
            destination,
            PreparedGraphicalOutput::Png {
                options: Box::new(raster_options(
                    raster,
                    embedded_images,
                    output_background.clone(),
                    &common.resources,
                )),
            },
            SvgPipelineKind::ResvgSafe,
        ),
        #[cfg(feature = "jpeg")]
        ResolvedOutput::Jpeg {
            destination,
            raster,
            embedded_images,
        } => (
            destination,
            PreparedGraphicalOutput::Jpeg {
                options: Box::new(raster_options(
                    raster,
                    embedded_images,
                    output_background.clone(),
                    &common.resources,
                )),
            },
            SvgPipelineKind::ResvgSafe,
        ),
        #[cfg(feature = "pdf")]
        ResolvedOutput::Pdf {
            destination,
            options,
            embedded_images,
            mmdc_fit_width_px,
        } => (
            destination,
            PreparedGraphicalOutput::Pdf {
                options: Box::new(pdf_options(
                    options,
                    embedded_images,
                    output_background.clone(),
                    &common,
                    mmdc_compat,
                    mmdc_fit_width_px,
                )),
            },
            SvgPipelineKind::ResvgSafe,
        ),
    };
    #[cfg(feature = "native-fonts")]
    let font_context =
        if let ResolvedFontContext::Mermaid { use_system, .. } = common.render.font_context {
            let fonts = &common.render.fonts;
            let options =
                native_font_options(fonts, &common.cwd, common.resources.profile(), use_system);
            Some(load_cli_font_context(
                options,
                fonts.system,
                &fonts.sources,
                #[cfg(feature = "outlined-svg")]
                matches!(output, PreparedGraphicalOutput::OutlinedSvg { .. }),
                #[cfg(not(feature = "outlined-svg"))]
                false,
                control,
            )?)
        } else {
            None
        };
    let pipeline = svg_output_pipeline(pipeline_kind, output_background.as_deref(), css.as_deref())
        .with_native_math_fallback(common.render.native_math_fallback);
    let pipeline = if mmdc_compat && !raw_svg && !matches!(pipeline_kind, SvgPipelineKind::Static) {
        pipeline.with_generation(merman::svg::SvgGeneration::Full)
    } else if !raw_svg && !matches!(&output, PreparedGraphicalOutput::Svg) {
        pipeline.with_generation(merman::svg::SvgGeneration::Static)
    } else {
        pipeline
    };
    let implicit_pipeline = !common.render.explicit_svg_pipeline && common.css_file.is_none();
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    let may_use_direct_paint = !raw_svg
        && implicit_pipeline
        && cfg!(feature = "draw-list")
        && common.render.svg_profile() != crate::cli::SvgProfileKind::Parity;
    let admission = match &output {
        PreparedGraphicalOutput::Svg => BackendAdmission::for_svg(&common.resources)?,
        #[cfg(feature = "draw-list")]
        PreparedGraphicalOutput::DrawListJson { .. }
        | PreparedGraphicalOutput::DrawListBin { .. } => {
            BackendAdmission::for_draw_list(&common.resources)?
        }
        #[cfg(feature = "outlined-svg")]
        PreparedGraphicalOutput::OutlinedSvg { .. } => {
            BackendAdmission::for_outlined_svg(&common.resources)?
        }
        #[cfg(feature = "png")]
        PreparedGraphicalOutput::Png { options } => BackendAdmission::for_raster(
            &common.resources,
            options,
            8,
            raw_svg,
            may_use_direct_paint,
        )?,
        #[cfg(feature = "jpeg")]
        PreparedGraphicalOutput::Jpeg { options } => BackendAdmission::for_raster(
            &common.resources,
            options,
            10,
            raw_svg,
            may_use_direct_paint,
        )?,
        #[cfg(feature = "pdf")]
        PreparedGraphicalOutput::Pdf { options } => {
            BackendAdmission::for_pdf(&common.resources, options, raw_svg, may_use_direct_paint)?
        }
    };

    let source = if raw_svg {
        #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
        {
            PreparedGraphicalSource::RawSvg(Box::new(PreparedRawSvg {
                environment: RenderEnvironment::deterministic()
                    .with_resource_policy(common.resources.render_policy()),
                fonts: match common.render.font_context {
                    ResolvedFontContext::RawSvg { use_system } => Some(PreparedRawSvgFonts::new(
                        &common.render.fonts,
                        &common.cwd,
                        common.resources.profile(),
                        use_system,
                    )),
                    _ => None,
                },
            }))
        }
        #[cfg(not(any(feature = "png", feature = "jpeg", feature = "pdf")))]
        {
            return Err(CliError::InvalidInput(
                "raw SVG input requires an encoded output feature".to_string(),
            ));
        }
    } else {
        let mut renderer = crate::config::renderer_for_resolved(
            &common.parse,
            &common.render,
            &common.resources,
            control,
        )?;
        if let Some(theme) = native_theme {
            renderer.svg = renderer.svg.with_native_theme(theme);
        }
        if let Some(color) = common.theme.background {
            renderer.svg = renderer.svg.with_background(color);
        }
        #[cfg(feature = "layout-shoal")]
        let renderer = {
            let mut renderer = renderer;
            let previous = common
                .render
                .preview_frame_in
                .as_deref()
                .map(|path| super::preview_frame::read(path, control))
                .transpose()?;
            let capture = common.render.preview_frame_out.is_some();
            if previous.is_some() || capture {
                renderer.svg.layout = renderer
                    .svg
                    .layout
                    .with_shoal_layout_frame(previous)
                    .with_shoal_frame_capture(capture);
            }
            renderer
        };
        #[cfg(feature = "native-fonts")]
        let renderer = if let Some(context) = &font_context {
            let environment = renderer
                .svg
                .environment
                .clone()
                .with_native_font_context(context.clone())
                .map_err(|error| CliError::from(merman::RenderError::from(error)))?;
            let environment = if matches!(
                common.render.font_context,
                ResolvedFontContext::Mermaid {
                    automatic: true,
                    ..
                }
            ) {
                environment.with_automatic_native_font_measurement(common.css_file.is_some())
            } else {
                environment
            };
            renderer.with_svg_environment(environment)
        } else {
            renderer
        };
        #[cfg(feature = "icons")]
        let renderer = if let Some(icon_registry) = load_icon_registry(
            &common.icons,
            common.icons.flags,
            &common.resources,
            &common.cwd,
            control,
            network,
        )? {
            let environment = renderer
                .svg
                .environment
                .clone()
                .with_icon_registry(icon_registry);
            renderer.with_svg_environment(environment)
        } else {
            renderer
        };
        PreparedGraphicalSource::Mermaid(Box::new(renderer))
    };

    Ok((
        destination,
        PreparedGraphicalRender {
            source,
            pipeline,
            implicit_pipeline,
            explain_label: common.explain_label,
            cli_layout: common.render.layout_backend,
            output,
            admission,
            quiet: common.quiet,
            #[cfg(feature = "layout-shoal")]
            preview_frame_out: common.render.preview_frame_out,
            #[cfg(feature = "native-fonts")]
            font_context,
            #[cfg(feature = "native-fonts")]
            font_diagnostics: !common.render.fonts.sources.is_empty()
                || common.render.fonts.measurement.is_some()
                || common.render.fonts.system.is_some(),
            #[cfg(feature = "native-fonts")]
            warn_on_font_fallback: common.warn_on_font_fallback,
        },
    ))
}

#[cfg(feature = "rustdoc")]
pub(crate) fn prepare_rustdoc_renderers(
    resources: &ResolvedResourcePolicy,
    control: &OperationControl,
) -> Result<PreparedRustdocRenderers, CliError> {
    let admission = BackendAdmission::for_svg(resources)?;
    Ok(PreparedRustdocRenderers {
        light: prepare_rustdoc_renderer("default", resources, admission.clone(), control)?,
        dark: prepare_rustdoc_renderer("dark", resources, admission, control)?,
    })
}

#[cfg(feature = "rustdoc")]
fn prepare_rustdoc_renderer(
    theme: &str,
    resources: &ResolvedResourcePolicy,
    admission: BackendAdmission,
    control: &OperationControl,
) -> Result<PreparedGraphicalRender, CliError> {
    let parse = crate::invocation::ResolvedParseOptions {
        suppress_errors: false,
        config_file: None,
        theme: Some(theme.to_string()),
        theme_precedence: None,
        runtime: crate::invocation::ResolvedRuntimeOptions {
            runtime_policy: merman::model::runtime::RuntimePolicy::deterministic(),
        },
    };
    let render = crate::invocation::ResolvedRenderOptions {
        requested_svg_profile: crate::cli::SvgProfileKind::Parity,
        explicit_svg_pipeline: false,
        native_math_fallback: merman::svg::NativeMathFallbackPolicy::Strict,
        layout_backend: None,
        prefer_shoal: None,
        compatibility_policy: Default::default(),
        #[cfg(feature = "layout-shoal")]
        preview_frame_in: None,
        #[cfg(feature = "layout-shoal")]
        preview_frame_out: None,
        #[cfg(feature = "native-fonts")]
        fonts: crate::cli::FontCliArgs {
            measurement: Some(crate::cli::FontMeasurementKind::Deterministic),
            ..Default::default()
        },
        #[cfg(feature = "native-fonts")]
        font_context: ResolvedFontContext::None,
        font_family: None,
        #[cfg(feature = "math")]
        math_renderer: Some(crate::cli::MathRendererKind::Ratex),
        #[cfg(not(feature = "math"))]
        math_renderer: Some(crate::cli::MathRendererKind::None),
        adaptation: merman::svg::LayoutAdaptation::None,
        container_width: None,
        container_height: None,
        svg_id: Some("merman-rustdoc".to_string()),
        hand_drawn_seed: None,
    };
    let renderer =
        crate::config::rustdoc_renderer_for_resolved(&parse, &render, resources, control)?;
    // Rustdoc admission must inspect raw renderer output before any lossy compatibility pass.
    let pipeline = SvgPipeline::parity();
    Ok(PreparedGraphicalRender {
        source: PreparedGraphicalSource::Mermaid(Box::new(renderer)),
        pipeline,
        implicit_pipeline: false,
        explain_label: None,
        cli_layout: None,
        output: PreparedGraphicalOutput::Svg,
        admission,
        quiet: true,
        #[cfg(feature = "layout-shoal")]
        preview_frame_out: None,
        #[cfg(feature = "native-fonts")]
        font_context: None,
        #[cfg(feature = "native-fonts")]
        font_diagnostics: false,
        #[cfg(feature = "native-fonts")]
        warn_on_font_fallback: false,
    })
}

fn read_resolved_input(
    input: &crate::invocation::ResolvedInput,
    suppress_implicit_warning: bool,
    limit: InputLimit,
    stdin: &mut dyn Read,
    stderr: &SharedWriter,
    control: &OperationControl,
) -> Result<String, CliError> {
    let path = match input {
        crate::invocation::ResolvedInput::File(path) => Some(path.as_path()),
        crate::invocation::ResolvedInput::Stdin if suppress_implicit_warning => {
            Some(Path::new("-"))
        }
        crate::invocation::ResolvedInput::Stdin => None,
    };
    read_input_controlled(
        path,
        suppress_implicit_warning,
        limit,
        stdin,
        stderr,
        control,
    )
}

#[cfg(feature = "svg")]
fn read_mmdc_input(
    resolved: &ResolvedMmdcRender,
    limit: InputLimit,
    stdin: &mut dyn Read,
    stderr: &SharedWriter,
    control: &OperationControl,
) -> Result<String, CliError> {
    let diagnostics = crate::diagnostics::DiagnosticSink::new(false, stderr);
    if resolved.warn_on_implicit_stdin {
        diagnostics.info(
            "No input file specified, reading from stdin. Use -i <input> to suppress this warning.",
        );
    }
    if resolved.warn_on_implicit_output_format {
        diagnostics.info(
            "No output format specified, using svg. Use -e <format> to suppress this warning.",
        );
    }
    read_resolved_input(&resolved.input, true, limit, stdin, stderr, control)
}

fn render_input_limit(raw_svg: bool, resources: &ResolvedResourcePolicy) -> InputLimit {
    #[cfg(feature = "svg")]
    if raw_svg {
        return InputLimit::new(
            merman::svg::ResourceLimitId::MaxSvgBytes.as_str(),
            resources
                .render_policy()
                .value(merman::svg::ResourceLimitId::MaxSvgBytes),
        )
        .with_profile(resources.profile());
    }
    let _ = raw_svg;
    InputLimit::new(
        merman::model::resources::InputResourceLimitId::MaxSourceBytes.as_str(),
        resources
            .input_policy()
            .value(merman::model::resources::InputResourceLimitId::MaxSourceBytes),
    )
    .with_profile(resources.profile())
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
fn embedded_image_limit(
    options: crate::invocation::ResolvedEmbeddedImageOptions,
) -> merman::svg::export::EmbeddedImageLimit {
    if options.unbounded {
        return merman::svg::export::EmbeddedImageLimit::unbounded();
    }
    let default = merman::svg::export::EmbeddedImageLimit::default();
    merman::svg::export::EmbeddedImageLimit::new(
        options.max_bytes_per_image.or(default.max_bytes_per_image),
        options.max_total_bytes.or(default.max_total_bytes),
        options
            .max_pixels_per_image
            .or(default.max_pixels_per_image),
        options.max_total_pixels.or(default.max_total_pixels),
    )
}

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "outlined-svg"
))]
fn conversion_limits(
    _resources: &ResolvedResourcePolicy,
) -> merman::svg::export::SvgConversionLimits {
    // Published export resource metadata marks SVG conversion recursion guards as `hard_cap: true`,
    // so they remain active even under `UnboundedForTrustedInput`.
    merman::svg::export::SvgConversionLimits::default()
}

#[cfg(any(feature = "png", feature = "jpeg"))]
fn raster_options(
    raster: crate::invocation::ResolvedRasterOptions,
    embedded_images: crate::invocation::ResolvedEmbeddedImageOptions,
    matte: Option<String>,
    resources: &ResolvedResourcePolicy,
) -> merman::svg::export::RasterOptions {
    let mut options = merman::svg::export::RasterOptions {
        scale: raster.scale,
        matte,
        ..Default::default()
    };
    #[cfg(feature = "jpeg")]
    if let Some(quality) = raster.jpeg_quality {
        options.jpeg_quality = quality;
    }
    if raster.fit_width.is_some() || raster.fit_height.is_some() {
        options.fit_to = Some(merman::svg::export::RasterFitBox::new(
            raster.fit_width,
            raster.fit_height,
        ));
    }
    if raster.unbounded {
        options.size_limit = merman::svg::export::RasterSizeLimit::unbounded();
    } else if raster.max_width.is_some()
        || raster.max_height.is_some()
        || raster.max_pixels.is_some()
    {
        let default = merman::svg::export::RasterSizeLimit::default();
        options.size_limit = merman::svg::export::RasterSizeLimit::new(
            raster.max_width.or(default.max_width),
            raster.max_height.or(default.max_height),
            raster.max_pixels.or(default.max_pixels),
        );
    }
    options.embedded_image_limit = embedded_image_limit(embedded_images);
    options.conversion_limits = conversion_limits(resources);
    options
}

#[cfg(feature = "pdf")]
fn pdf_options(
    pdf: crate::invocation::ResolvedPdfOptions,
    embedded_images: crate::invocation::ResolvedEmbeddedImageOptions,
    page_paint: Option<String>,
    common: &ResolvedRenderCommon,
    mmdc_compat: bool,
    mmdc_fit_width_px: Option<f32>,
) -> merman::svg::export::PdfOptions {
    let page_policy = if !mmdc_compat {
        merman::svg::export::PdfPagePolicy::FitSvg
    } else if let Some(max_width_px) = mmdc_fit_width_px {
        merman::svg::export::PdfPagePolicy::FitCssWidth { max_width_px }
    } else {
        merman::svg::export::PdfPagePolicy::Fixed {
            width_pt: MMDC_DEFAULT_PDF_WIDTH_PT,
            height_pt: MMDC_DEFAULT_PDF_HEIGHT_PT,
        }
    };
    let mut options = merman::svg::export::PdfOptions::default().with_page_policy(page_policy);
    if let Some(filter_scale) = pdf.filter_scale {
        options.filter_scale = filter_scale;
    }
    if pdf.filter_images_unbounded {
        options.filter_image_limit = merman::svg::export::PdfFilterImageLimit::unbounded();
    } else if let Some(max_pixels) = pdf.max_filter_image_pixels {
        options.filter_image_limit =
            merman::svg::export::PdfFilterImageLimit::new(Some(max_pixels));
    }
    options.page_paint = page_paint;
    options.embedded_image_limit = embedded_image_limit(embedded_images);
    options.conversion_limits = conversion_limits(&common.resources);
    options
}

#[cfg(all(test, feature = "rustdoc"))]
mod tests {
    use super::*;
    use crate::runtime::SharedWriter;

    fn render(renderer: &PreparedGraphicalRender, source: &str, stderr: &SharedWriter) -> String {
        crate::render::execute_rustdoc_svg_raw(
            renderer,
            &renderer.pipeline,
            source,
            &merman::OperationControl::new(),
            stderr,
            std::convert::identity,
        )
        .expect("Rustdoc SVG render")
    }

    #[test]
    fn rustdoc_theme_variants_override_source_theme_directives() {
        let resources = ResolvedResourcePolicy::for_profile(
            merman::model::resources::CLI_DEFAULT_RESOURCE_PROFILE,
        );
        let renderers = prepare_rustdoc_renderers(&resources, &merman::OperationControl::new())
            .expect("Rustdoc renderers");
        let stderr = SharedWriter::new(Vec::<u8>::new());
        let plain = "flowchart TD\nA-->B\n";
        let source_theme = "%%{init: {\"theme\": \"forest\"}}%%\nflowchart TD\nA-->B\n";

        let plain_light = render(&renderers.light, plain, &stderr);
        let plain_dark = render(&renderers.dark, plain, &stderr);
        let source_light = render(&renderers.light, source_theme, &stderr);
        let source_dark = render(&renderers.dark, source_theme, &stderr);

        assert_ne!(
            plain_light, plain_dark,
            "Rustdoc variants must remain distinct"
        );
        assert_eq!(
            source_light, plain_light,
            "source config must not replace the fixed Rustdoc light theme"
        );
        assert_eq!(
            source_dark, plain_dark,
            "source config must not replace the fixed Rustdoc dark theme"
        );
    }
}
