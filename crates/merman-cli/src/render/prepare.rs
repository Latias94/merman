use super::admission::BackendAdmission;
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
#[cfg(feature = "native-fonts")]
use merman::model::resources::ResourceProfile;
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
    pub(super) source: PreparedGraphicalSource,
    pub(super) pipeline: SvgPipeline,
    pub(super) output: PreparedGraphicalOutput,
    pub(super) admission: BackendAdmission,
    pub(super) quiet: bool,
    #[cfg(feature = "layout-shoal")]
    pub(super) preview_frame_out: Option<std::path::PathBuf>,
    #[cfg(feature = "native-fonts")]
    pub(super) font_context: Option<merman::svg::export::NativeFontContext>,
    #[cfg(feature = "native-fonts")]
    pub(super) font_diagnostics: bool,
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

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
pub(super) struct PreparedRawSvgFonts {
    options: merman::svg::export::NativeFontOptions,
    system: Option<crate::cli::FontSystemKind>,
    sources: Vec<crate::cli::FontSource>,
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
type RawSvgFontLoader<'a> = dyn FnMut(
        bool,
        &OperationControl,
    ) -> Result<
        Option<merman::svg::export::NativeFontContext>,
        merman::svg::export::NativeFontError,
    > + Send
    + 'a;

#[cfg(feature = "svg")]
#[derive(Clone)]
pub(super) enum PreparedGraphicalOutput {
    Svg,
    #[cfg(feature = "png")]
    Png {
        options: merman::svg::export::RasterOptions,
    },
    #[cfg(feature = "jpeg")]
    Jpeg {
        options: merman::svg::export::RasterOptions,
    },
    #[cfg(feature = "pdf")]
    Pdf {
        options: merman::svg::export::PdfOptions,
    },
}

#[cfg(feature = "svg")]
impl PreparedGraphicalOutput {
    #[allow(
        unused_mut,
        reason = "Encoded formats alone supply an export backdrop."
    )]
    pub(super) fn target(&self, mut svg: merman::SvgRequest) -> merman::RenderTarget {
        match self {
            Self::Svg => merman::RenderTarget::Svg(svg),
            #[cfg(feature = "png")]
            Self::Png { options } => {
                svg.environment
                    .set_export_backdrop(options.matte.as_deref(), None);
                merman::RenderTarget::Document(svg)
            }
            #[cfg(feature = "jpeg")]
            Self::Jpeg { options } => {
                svg.environment.set_export_backdrop(
                    options.matte.as_deref(),
                    Some(merman::svg::export::RasterOptions::DEFAULT_JPEG_MATTE),
                );
                merman::RenderTarget::Document(svg)
            }
            #[cfg(feature = "pdf")]
            Self::Pdf { options } => {
                svg.environment
                    .set_export_backdrop(options.page_paint.as_deref(), None);
                merman::RenderTarget::Document(svg)
            }
        }
    }
}

pub(crate) fn prepare_render_for_native(
    resolved: ResolvedSingleRender,
    publications: PublicationGuards,
    control: OperationControl,
    stdin: &mut dyn Read,
    stderr: &SharedWriter,
    #[cfg(feature = "network-icons")] network: &mut dyn crate::network::NetworkAcquirer,
) -> Result<PreparedWorkflow, CliError> {
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    let raw_svg = matches!(resolved.input_kind, crate::cli::RenderInputKind::Svg);
    #[cfg(not(any(feature = "png", feature = "jpeg", feature = "pdf")))]
    let raw_svg = false;
    let native_theme = crate::theme::prepare(&resolved.common.theme, stdin, &control)?;
    let limit = render_input_limit(raw_svg, &resolved.common.resources);
    let source = read_resolved_input(&resolved.input, true, limit, stdin, stderr, &control)?;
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
        #[cfg(feature = "network-icons")]
        network,
    )
    .map(|render| PreparedWorkflow::Single(Box::new(render)))
}

#[cfg(feature = "markdown")]
pub(crate) fn prepare_render_for_batch(
    resolved: ResolvedBatchRender,
    publications: PublicationGuards,
    control: OperationControl,
    stdin: &mut dyn Read,
    stderr: &SharedWriter,
) -> Result<PreparedWorkflow, CliError> {
    let native_theme = crate::theme::prepare(&resolved.common.theme, stdin, &control)?;
    let source = read_resolved_input(
        &resolved.input,
        true,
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
        .expect("native batch normalization always selects a file target")
        .to_path_buf();
    let quiet = resolved.common.quiet;
    Ok(PreparedWorkflow::Markdown(Box::new(PreparedBatch {
        dialect: BatchDialect::NativeBatchV1,
        source,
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
    control: OperationControl,
    stdin: &mut dyn Read,
    stderr: &SharedWriter,
    #[cfg(feature = "network-icons")] network: &mut dyn crate::network::NetworkAcquirer,
) -> Result<PreparedWorkflow, CliError> {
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
        return prepare_mmdc_markdown(resolved, publications, control, stdin, stderr);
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
        stdin,
        stderr,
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
        #[cfg(feature = "network-icons")]
        network,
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
    #[cfg(feature = "network-icons")] network: &mut dyn crate::network::NetworkAcquirer,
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
    let _ = (raw_svg, mmdc_compat);
    crate::operation::checkpoint(&control, merman::OperationPhase::Admission)?;
    match output {
        #[cfg(feature = "ascii")]
        ResolvedOutput::Text {
            destination,
            options,
            resources: legacy_resources,
            viewport,
            report,
        } => {
            #[cfg(all(feature = "native-fonts", feature = "svg"))]
            if !common.render.fonts.sources.is_empty()
                || common.render.fonts.measurement.is_some()
                || common.render.fonts.system.is_some()
                || common.render.fonts.max_bytes.is_some()
                || common.render.fonts.max_measurements.is_some()
            {
                return Err(CliError::InvalidInput(
                    "native font options require SVG, PNG, JPEG, or PDF output".to_string(),
                ));
            }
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
                options: *options,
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
                #[cfg(feature = "network-icons")]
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
    #[cfg(feature = "network-icons")] network: &mut dyn crate::network::NetworkAcquirer,
) -> Result<(ResolvedDestination, PreparedGraphicalRender), CliError> {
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
        #[cfg(feature = "ascii")]
        ResolvedOutput::Text { .. } => {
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
                options: raster_options(
                    raster,
                    embedded_images,
                    output_background.clone(),
                    &common.resources,
                ),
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
                options: raster_options(
                    raster,
                    embedded_images,
                    output_background.clone(),
                    &common.resources,
                ),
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
                options: pdf_options(
                    options,
                    embedded_images,
                    output_background.clone(),
                    &common,
                    mmdc_compat,
                    mmdc_fit_width_px,
                ),
            },
            SvgPipelineKind::ResvgSafe,
        ),
    };
    #[cfg(feature = "native-fonts")]
    let font_context = if raw_svg {
        None
    } else {
        let svg_output = matches!(&output, PreparedGraphicalOutput::Svg);
        let context = prepare_font_context(
            &common.render.fonts,
            &common.cwd,
            common.resources.profile(),
            svg_output,
            control,
        )?;
        if common.render.fonts.max_bytes.is_some() && context.is_none() && !svg_output {
            return Err(CliError::InvalidInput(
                "--font-max-bytes requires a native font context for encoded output. Use --font-system on or --font-file PATH and omit --font-measurement deterministic.".to_owned(),
            ));
        }
        context
    };
    #[cfg(feature = "native-fonts")]
    if font_context.is_some() && css.as_ref().is_some_and(|css| !css.trim().is_empty()) {
        return Err(CliError::InvalidInput(
            "native text measurement does not support --css-file (post-layout styling); configure typography through Mermaid configuration, or use --font-measurement deterministic without font sources".to_string(),
        ));
    }
    let pipeline = svg_output_pipeline(pipeline_kind, output_background.as_deref(), css.as_deref());
    let pipeline = if !mmdc_compat && !raw_svg && !matches!(&output, PreparedGraphicalOutput::Svg) {
        pipeline.with_generation(merman::svg::SvgGeneration::Static)
    } else {
        pipeline
    };
    let admission = match &output {
        PreparedGraphicalOutput::Svg => BackendAdmission::for_svg(&common.resources)?,
        #[cfg(feature = "png")]
        PreparedGraphicalOutput::Png { options } => {
            BackendAdmission::for_raster(&common.resources, options, 8, raw_svg)?
        }
        #[cfg(feature = "jpeg")]
        PreparedGraphicalOutput::Jpeg { options } => {
            BackendAdmission::for_raster(&common.resources, options, 10, raw_svg)?
        }
        #[cfg(feature = "pdf")]
        PreparedGraphicalOutput::Pdf { options } => {
            BackendAdmission::for_pdf(&common.resources, options, raw_svg)?
        }
    };

    let source = if raw_svg {
        #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
        {
            PreparedGraphicalSource::RawSvg(Box::new(PreparedRawSvg {
                environment: RenderEnvironment::deterministic()
                    .with_resource_policy(common.resources.render_policy()),
                fonts: PreparedRawSvgFonts::from_args(
                    &common.render.fonts,
                    &common.cwd,
                    common.resources.profile(),
                )?,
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
            if previous.is_some() || common.render.preview_frame_out.is_some() {
                renderer.svg.layout = renderer.svg.layout.with_shoal_layout_frame(previous);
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
                .map_err(|error| native_font_error(error, &[]))?;
            renderer.with_svg_environment(environment)
        } else {
            renderer
        };
        #[cfg(feature = "icons")]
        let renderer = if let Some(icon_registry) = load_icon_registry(
            &common.icons,
            &common.resources,
            &common.cwd,
            control,
            #[cfg(feature = "network-icons")]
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
        },
    ))
}

#[cfg(feature = "rustdoc")]
pub(crate) fn prepare_rustdoc_renderers(
    resources: &ResolvedResourcePolicy,
    control: &OperationControl,
) -> Result<PreparedRustdocRenderers, CliError> {
    Ok(PreparedRustdocRenderers {
        light: prepare_rustdoc_renderer("default", resources, control)?,
        dark: prepare_rustdoc_renderer("dark", resources, control)?,
    })
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
impl PreparedRawSvgFonts {
    fn from_args(
        args: &crate::cli::FontCliArgs,
        cwd: &Path,
        profile: ResourceProfile,
    ) -> Result<Option<Self>, CliError> {
        use crate::cli::FontSystemKind;

        if args.max_measurements.is_some() {
            return Err(CliError::InvalidInput(
                "--font-max-measurements requires native Mermaid text measurement; raw SVG is not relaid out".to_owned(),
            ));
        }
        if args.measurement.is_some() {
            return Err(CliError::InvalidInput(
                "--font-measurement is only supported for Mermaid input; raw SVG is not relaid out"
                    .to_owned(),
            ));
        }
        let explicit = !args.sources.is_empty();
        if !explicit
            && args.system.is_none()
            && args.max_bytes.is_none()
            && !cfg!(feature = "system-fonts")
        {
            return Ok(None);
        }
        let use_system = args
            .system
            .map_or(!explicit, |mode| mode != FontSystemKind::Off);
        Ok(Some(Self {
            options: native_font_options(args, cwd, profile, use_system),
            system: args.system,
            sources: args.sources.clone(),
        }))
    }

    pub(super) fn prepare_export<T>(
        &self,
        prepare: impl FnOnce(&mut RawSvgFontLoader<'_>) -> Result<T, merman::svg::export::ExportError>,
    ) -> Result<T, CliError> {
        use merman::svg::export::ExportError;

        let mut loader_failed = false;
        let result = prepare(&mut |needs_fonts, control| {
            if self.sources.is_empty() && (!needs_fonts || !self.options.system_fonts) {
                return Ok(None);
            }
            let mut options = self.options.clone();
            options.system_fonts &= needs_fonts;
            load_native_font_context(options, self.system, control)
                .map(Some)
                .inspect_err(|_| loader_failed = true)
        });
        result.map_err(|error| match error {
            ExportError::FontSourceUnavailable if !self.options.system_fonts => {
                CliError::InvalidInput(
                    "--font-system off requires explicit fonts to paint SVG text; provide --font-file or --font-dir".to_owned(),
                )
            }
            ExportError::NativeFont(error) if loader_failed => native_font_error(error, &self.sources),
            other => merman::RenderError::from(other).into(),
        })
    }
}

#[cfg(feature = "native-fonts")]
fn prepare_font_context(
    args: &crate::cli::FontCliArgs,
    cwd: &Path,
    profile: ResourceProfile,
    svg_output: bool,
    control: &OperationControl,
) -> Result<Option<merman::svg::export::NativeFontContext>, CliError> {
    use crate::cli::{FontMeasurementKind, FontSystemKind};

    let explicit = !args.sources.is_empty();
    let requested_system = args.system.filter(|kind| *kind != FontSystemKind::Off);
    let native_requested = args.measurement == Some(FontMeasurementKind::Native)
        || (!svg_output && args.measurement.is_none() && cfg!(feature = "system-fonts"));
    if args.max_measurements.is_some()
        && (args.measurement == Some(FontMeasurementKind::Deterministic)
            || !(explicit || native_requested || requested_system.is_some()))
    {
        return Err(CliError::InvalidInput(
            "--font-max-measurements requires native text measurement; provide --font-file or --font-dir, or select --font-measurement native".to_owned(),
        ));
    }
    if explicit && args.measurement == Some(FontMeasurementKind::Deterministic) {
        return Err(CliError::InvalidInput(
            "explicit fonts cannot be combined with --font-measurement deterministic for Mermaid input".to_string(),
        ));
    }
    if args.measurement == Some(FontMeasurementKind::Deterministic) {
        if let Some(kind) = requested_system {
            return Err(CliError::InvalidInput(format!(
                "--font-system {} conflicts with --font-measurement deterministic; omit --font-system to retain the compatibility measurement path",
                kind.name(),
            )));
        }
        if !svg_output && args.system == Some(FontSystemKind::Off) {
            return Err(CliError::InvalidInput(
                "--font-system off requires explicit fonts for encoded output; provide --font-file or --font-dir".to_string(),
            ));
        }
        return Ok(None);
    }
    let use_system = requested_system.is_some()
        || (!explicit
            && native_requested
            && args.system != Some(FontSystemKind::Off)
            && cfg!(feature = "system-fonts"));
    if use_system && !cfg!(feature = "system-fonts") {
        return Err(CliError::InvalidInput(
            "missing capability: system-fonts; this CLI build cannot discover system fonts; provide --font-file or --font-dir".to_string(),
        ));
    }
    if !explicit && !use_system {
        if args.system == Some(FontSystemKind::Off) && (!svg_output || native_requested) {
            return Err(CliError::InvalidInput(
                "--font-system off leaves no fonts for native measurement or encoded painting; provide --font-file or --font-dir, or use --font-measurement deterministic for Mermaid SVG output".to_string(),
            ));
        }
        if native_requested {
            return Err(CliError::InvalidInput(
                "missing capability: system-fonts; --font-measurement native requires --font-file or --font-dir in this CLI build".to_string(),
            ));
        }
        return Ok(None);
    }
    let options = native_font_options(args, cwd, profile, use_system);
    load_cli_font_context(options, args.system, &args.sources, control).map(Some)
}

#[cfg(feature = "native-fonts")]
fn native_font_options(
    args: &crate::cli::FontCliArgs,
    cwd: &Path,
    profile: ResourceProfile,
    use_system: bool,
) -> merman::svg::export::NativeFontOptions {
    use crate::cli::FontSource;
    use merman::svg::export::NativeFontOptions;

    let mut options = NativeFontOptions::default().with_system_fonts(use_system);
    if let Some(maximum) = args.max_bytes {
        options.limits.max_bytes = maximum;
    } else if cfg!(target_os = "macos")
        && use_system
        && matches!(
            profile,
            ResourceProfile::TrustedNative | ResourceProfile::UnboundedForTrustedInput
        )
    {
        // Apple Color Emoji and a CJK collection can exceed 256 MiB together.
        options.limits.max_bytes = 384 * 1024 * 1024;
    }
    if let Some(maximum) = args.max_measurements {
        options.limits.max_measurements = maximum;
    }
    for source in &args.sources {
        let resolve = |path: &std::path::PathBuf| {
            if path.is_absolute() {
                path.clone()
            } else {
                cwd.join(path)
            }
        };
        options = match source {
            FontSource::File(path) => options.with_font_file(resolve(path)),
            FontSource::Directory(path) => options.with_font_dir(resolve(path)),
        };
    }
    options
}

#[cfg(feature = "native-fonts")]
fn load_cli_font_context(
    options: merman::svg::export::NativeFontOptions,
    system: Option<crate::cli::FontSystemKind>,
    sources: &[crate::cli::FontSource],
    control: &OperationControl,
) -> Result<merman::svg::export::NativeFontContext, CliError> {
    let result = load_native_font_context(options, system, control);
    crate::operation::checkpoint(control, merman::OperationPhase::Admission)?;
    result.map_err(|error| native_font_error(error, sources))
}

#[cfg(feature = "native-fonts")]
fn load_native_font_context(
    options: merman::svg::export::NativeFontOptions,
    system: Option<crate::cli::FontSystemKind>,
    control: &OperationControl,
) -> Result<merman::svg::export::NativeFontContext, merman::svg::export::NativeFontError> {
    #[cfg(feature = "platform-system-font-query")]
    {
        use crate::cli::FontSystemKind;
        use merman::svg::export::NativeFontError;
        if options.system_fonts && FontSystemKind::platform_selected(system) {
            if system == Some(FontSystemKind::Platform) {
                return options.load_platform(control);
            }
            return match options.clone().load_platform(control) {
                Err(NativeFontError::PlatformDiscoveryUnavailable { .. }) => options.load(control),
                result => result,
            };
        }
    }
    #[cfg(not(feature = "platform-system-font-query"))]
    let _ = system;
    options.load(control)
}

#[cfg(feature = "native-fonts")]
fn native_font_error(
    error: merman::svg::export::NativeFontError,
    sources: &[crate::cli::FontSource],
) -> CliError {
    use crate::cli::FontSource;
    use crate::error::FontBudgetActivity;
    use merman::svg::export::NativeFontError;
    if let Some(("native_font_bytes", actual, maximum)) = error.resource_limit() {
        let path = match (&error, sources) {
            (
                NativeFontError::Limit {
                    resource: "font-bytes",
                    ..
                },
                [FontSource::File(path) | FontSource::Directory(path)],
            ) => Some(path.clone()),
            _ => None,
        };
        return CliError::NativeFontByteLimit {
            activity: FontBudgetActivity::Load(path),
            actual,
            maximum,
        };
    }
    match error {
        NativeFontError::Source { path, message } => CliError::Io(std::io::Error::other(format!(
            "font source {}: {}",
            crate::error::safe_path(path),
            merman::normalize_terminal_diagnostic(&message)
        ))),
        cancelled @ NativeFontError::Operation(merman::model::OperationLedgerError::Cancelled(
            _,
        )) => merman::RenderError::from(cancelled).into(),
        other => CliError::Io(std::io::Error::other(other)),
    }
}

#[cfg(feature = "rustdoc")]
fn prepare_rustdoc_renderer(
    theme: &str,
    resources: &ResolvedResourcePolicy,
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
        #[cfg(feature = "layout-shoal")]
        preview_frame_in: None,
        #[cfg(feature = "layout-shoal")]
        preview_frame_out: None,
        #[cfg(feature = "native-fonts")]
        fonts: crate::cli::FontCliArgs {
            measurement: Some(crate::cli::FontMeasurementKind::Deterministic),
            ..Default::default()
        },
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
        output: PreparedGraphicalOutput::Svg,
        admission: BackendAdmission::for_svg(resources)?,
        quiet: true,
        #[cfg(feature = "layout-shoal")]
        preview_frame_out: None,
        #[cfg(feature = "native-fonts")]
        font_context: None,
        #[cfg(feature = "native-fonts")]
        font_diagnostics: false,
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

#[cfg(all(test, feature = "native-fonts"))]
mod font_policy_tests {
    use super::{ResourceProfile, native_font_options, prepare_font_context};
    use crate::cli::{FontCliArgs, FontMeasurementKind, FontSystemKind};

    #[test]
    fn system_and_explicit_font_loads_report_the_same_byte_quota() {
        use crate::cli::FontSource;
        use crate::error::{CliError, FontBudgetActivity};
        use merman::svg::export::NativeFontError;
        use std::path::PathBuf;

        let font = PathBuf::from("example.ttf");
        for (resource, expected) in [
            ("font-bytes", Some(font.as_path())),
            ("system-font-bytes", None),
        ] {
            let error = super::native_font_error(
                NativeFontError::Limit {
                    resource,
                    actual: 129,
                    limit: 128,
                },
                &[FontSource::File(font.clone())],
            );
            assert!(matches!(
                error,
                CliError::NativeFontByteLimit {
                    activity: FontBudgetActivity::Load(path),
                    actual: 129,
                    maximum: 128,
                } if path.as_deref() == expected
            ));
        }
    }

    #[cfg(feature = "platform-system-font-query")]
    #[test]
    fn explicit_provider_takes_precedence_over_the_compiled_default() {
        let selects_platform = FontSystemKind::platform_selected;
        assert!(selects_platform(Some(FontSystemKind::Platform)));
        assert!(!selects_platform(Some(FontSystemKind::Bounded)));
        assert!(!selects_platform(Some(FontSystemKind::Off)));
        let platform_default = cfg!(any(
            feature = "platform-system-font-default",
            all(windows, feature = "windows-platform-font-default")
        ));
        assert_eq!(selects_platform(Some(FontSystemKind::On)), platform_default);
        assert_eq!(selects_platform(None), platform_default);
    }

    #[test]
    fn deterministic_svg_policies_do_not_prepare_a_font_context() {
        let policies = [
            FontCliArgs::default(),
            FontCliArgs {
                max_bytes: Some(1),
                ..Default::default()
            },
            FontCliArgs {
                measurement: Some(FontMeasurementKind::Deterministic),
                ..Default::default()
            },
            FontCliArgs {
                system: Some(FontSystemKind::Off),
                ..Default::default()
            },
        ];
        let cwd = std::env::current_dir().unwrap();
        for policy in policies {
            let context = prepare_font_context(
                &policy,
                &cwd,
                ResourceProfile::TrustedNative,
                true,
                &merman::OperationControl::new(),
            )
            .unwrap();
            assert!(
                context.is_none(),
                "deterministic layout must not acquire fonts"
            );
        }
    }

    #[test]
    fn unbounded_profile_keeps_the_trusted_system_font_allowance() {
        let cwd = std::env::current_dir().unwrap();
        let trusted = native_font_options(
            &FontCliArgs::default(),
            &cwd,
            ResourceProfile::TrustedNative,
            true,
        );
        let unbounded = native_font_options(
            &FontCliArgs::default(),
            &cwd,
            ResourceProfile::UnboundedForTrustedInput,
            true,
        );
        assert_eq!(trusted.limits.max_bytes, unbounded.limits.max_bytes);
    }

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    #[test]
    fn raw_svg_font_loader_preserves_the_first_terminal_exit_status() {
        use super::{OperationControl, PreparedRawSvgFonts};
        use crate::cli::FontSource;
        use merman::OperationPhase;
        use merman::model::{
            OperationResourceDomain, OperationResourceLimitExceeded, OperationResourceProvenance,
        };
        use merman::svg::export::ExportError;
        use std::{path::Path, process::ExitCode, time::Duration};

        let fonts = PreparedRawSvgFonts::from_args(
            &FontCliArgs {
                sources: vec![FontSource::File("unused.ttf".into())],
                system: Some(FontSystemKind::Off),
                ..Default::default()
            },
            Path::new("."),
            ResourceProfile::TrustedNative,
        )
        .unwrap()
        .expect("explicit font requires a loader");
        let load_error = |control: &OperationControl| {
            fonts
                .prepare_export(|load| load(true, control).map(drop).map_err(ExportError::from))
                .expect_err("the terminal must stop font loading")
        };

        let requested = OperationControl::new();
        requested.cancel();
        let error = load_error(&requested);
        assert_eq!(error.exit_code(), ExitCode::from(130));
        assert_eq!(
            error.to_string(),
            "operation cancelled during admission: requested"
        );

        let expired = OperationControl::new().with_deadline(Duration::ZERO);
        let error = load_error(&expired);
        assert_eq!(error.exit_code(), ExitCode::from(1));
        assert_eq!(
            error.to_string(),
            "operation cancelled during admission: deadline_exceeded"
        );

        let limited = OperationControl::new();
        let first = limited.terminate_resource_limit(OperationResourceLimitExceeded {
            id: "native_font_bytes",
            phase: OperationPhase::Admission,
            resource_phase: "native-font-load",
            limit: 1,
            consumed: 0,
            requested: 2,
            provenance: OperationResourceProvenance::new(OperationResourceDomain::Export, None, []),
        });
        limited.cancel();
        let error = load_error(&limited);
        assert_eq!(error.exit_code(), ExitCode::from(3));
        assert_eq!(error.to_string(), format!("I/O error: {first}"));
    }
}

#[cfg(all(test, feature = "rustdoc"))]
mod tests {
    use super::*;
    use crate::runtime::SharedWriter;

    fn render(renderer: &PreparedGraphicalRender, source: &str, stderr: &SharedWriter) -> Vec<u8> {
        crate::render::execute_rustdoc_svg_raw(
            renderer,
            &renderer.pipeline,
            source,
            &merman::OperationControl::new(),
            stderr,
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

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
fn conversion_limits(
    resources: &ResolvedResourcePolicy,
) -> merman::svg::export::SvgConversionLimits {
    if matches!(
        resources.profile(),
        merman::model::resources::ResourceProfile::UnboundedForTrustedInput
    ) {
        merman::svg::export::SvgConversionLimits::unbounded()
    } else {
        merman::svg::export::SvgConversionLimits::default()
    }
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
