use super::*;
#[cfg(feature = "markdown")]
use crate::cli::BatchArgs;
#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
use crate::cli::EmbeddedImageCliArgs;
#[cfg(feature = "pdf")]
use crate::cli::PdfCliArgs;
#[cfg(any(feature = "png", feature = "jpeg"))]
use crate::cli::RasterCliArgs;
#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
use crate::cli::RenderInputKind;
#[cfg(feature = "svg")]
use crate::cli::{MmdcArgs, MmdcOutputFormat, RenderCliArgs};
use crate::cli::{NativeRenderOptions, NativeThemeCliArgs, RenderArgs, RenderFormat};
#[cfg(feature = "ascii")]
use crate::cli::{
    TextCharset, TextColorMode, TextDirection, TextGraphPresentation, TextGraphRoutingSpace,
    TextLayoutProfile, TextOutputCliArgs, TextWidthProfile,
};
use crate::io::is_native_markdown_path;
use std::ffi::OsStr;
use std::time::Duration;

#[cfg(feature = "outlined-svg")]
fn resolve_svg_outlines(
    enabled: bool,
    format: RenderFormat,
    pipeline: Option<crate::cli::SvgPipelineKind>,
    fonts: &mut crate::cli::FontCliArgs,
) -> Result<(), CliError> {
    use crate::cli::{FontMeasurementKind, FontSystemKind, SvgPipelineKind};

    if !enabled {
        return Ok(());
    }
    if format != RenderFormat::Svg {
        return Err(CliError::InvalidInput(
            "--svg-outlines requires --format svg".to_owned(),
        ));
    }
    if !matches!(pipeline, None | Some(SvgPipelineKind::ResvgSafe)) {
        return Err(CliError::InvalidInput(
            "--svg-outlines requires --svg-pipeline resvg-safe when a pipeline is specified"
                .to_owned(),
        ));
    }
    if fonts.measurement == Some(FontMeasurementKind::Deterministic) {
        return Err(CliError::InvalidInput(
            "--svg-outlines requires shared native text measurement and cannot be combined with --font-measurement deterministic"
                .to_owned(),
        ));
    }
    if fonts.system == Some(FontSystemKind::Off) && fonts.sources.is_empty() {
        return Err(CliError::InvalidInput(
            "--svg-outlines with --font-system off requires explicit fonts; provide --font-file or --font-dir"
                .to_owned(),
        ));
    }
    fonts.measurement = Some(FontMeasurementKind::Native);
    Ok(())
}

#[cfg(any(feature = "svg", feature = "ascii"))]
pub(super) fn normalize_render(
    #[allow(unused_mut)] mut args: RenderArgs,
    facts: &InvocationFacts,
) -> Result<ResolvedSingleRender, CliError> {
    let runtime_policy =
        resolve_render_runtime_policy(&args.options.graphical.parse, args.options.graphical.quiet)?;
    let resources = resolve_resource_policy(args.resources.clone())?;
    let input = resolve_native_input(args.input, facts.stdin_is_terminal, "render")?;
    validate_theme_stdin(&input, &args.options.graphical.theme)?;
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    let input_kind = resolve_input_kind(args.input_kind, &input);
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    let raw_svg = input_kind == RenderInputKind::Svg;
    #[cfg(not(any(feature = "png", feature = "jpeg", feature = "pdf")))]
    let raw_svg = false;
    if !raw_svg && input.file().is_some_and(is_native_markdown_path) {
        let message = if cfg!(feature = "markdown") {
            "render accepts one Mermaid diagram. Use `merman-cli batch` for Markdown input."
        } else {
            "render accepts one Mermaid diagram. For Markdown input, pipe the contents of one Mermaid code block to `merman-cli render -`."
        };
        return Err(CliError::InvalidInput(message.to_owned()));
    }
    let format = infer_native_format(args.output.as_deref(), args.options.format)?;
    #[cfg(feature = "outlined-svg")]
    let outlined_svg = args.options.graphical.outlines.svg_outlines;
    #[cfg(all(
        feature = "outlined-svg",
        any(feature = "png", feature = "jpeg", feature = "pdf")
    ))]
    if outlined_svg && raw_svg {
        return Err(CliError::InvalidInput(
            "--svg-outlines requires Mermaid input so text layout and glyph outlining share the same font context".to_owned(),
        ));
    }
    #[cfg(feature = "outlined-svg")]
    resolve_svg_outlines(
        outlined_svg,
        format,
        args.options.graphical.svg_pipeline,
        &mut args.options.graphical.render.fonts,
    )?;
    #[cfg(all(
        feature = "svg",
        feature = "ascii",
        any(feature = "layout-shoal", feature = "diagram-kanban")
    ))]
    if args.fit_width && format.is_text() {
        return Err(CliError::InvalidInput(
            "--fit-width requires SVG-based output".to_owned(),
        ));
    }
    #[cfg(all(
        any(feature = "png", feature = "jpeg", feature = "pdf"),
        any(feature = "layout-shoal", feature = "diagram-kanban")
    ))]
    if args.fit_width && raw_svg {
        return Err(CliError::InvalidInput(
            "--fit-width requires Mermaid input".to_owned(),
        ));
    }
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    if raw_svg && !format.requires_svg_encoding() {
        return Err(CliError::InvalidInput(
            "SVG input requires a compiled PNG, JPEG, or PDF output format".to_string(),
        ));
    }
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    if raw_svg {
        validate_raw_svg_options(&args.options.graphical)?;
    }
    validate_native_output_options(format, &args.options)?;
    #[cfg(feature = "layout-shoal")]
    if args.preview_frame_in.is_some() || args.preview_frame_out.is_some() {
        if format != RenderFormat::Svg {
            return Err(CliError::InvalidInput(
                "preview layout frames require Mermaid input and SVG output".to_owned(),
            ));
        }
        if [
            args.preview_frame_in.as_deref(),
            args.preview_frame_out.as_deref(),
        ]
        .contains(&Some(Path::new("-")))
        {
            return Err(CliError::InvalidInput(
                "preview layout frames require separate files".to_owned(),
            ));
        }
    }
    let destination = resolve_single_destination(args.output, &input, format);
    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "draw-list"
    ))]
    validate_binary_stdout(format, &destination, facts)?;
    let output = resolved_native_output(format, destination, &args.options, facts)?;
    let graphical = args.options.graphical;
    #[cfg(feature = "native-fonts")]
    let font_context = {
        #[cfg(not(feature = "outlined-svg"))]
        let outlined_svg = false;
        resolve_render_font_context(
            &graphical.render.fonts,
            format,
            outlined_svg,
            graphical.css_file.as_deref(),
            #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
            raw_svg,
        )?
    };
    let common = resolve_native_common(
        &input,
        graphical,
        args.operation,
        runtime_policy,
        resources,
        working_directory(facts)?,
        #[cfg(feature = "native-fonts")]
        font_context,
    )?;
    #[cfg(all(
        feature = "svg",
        any(feature = "layout-shoal", feature = "diagram-kanban")
    ))]
    let common = {
        let mut common = common;
        if args.fit_width {
            common.render.adaptation = merman::svg::LayoutAdaptation::FitWidth;
        }
        #[cfg(feature = "layout-shoal")]
        {
            common.render.preview_frame_in = args.preview_frame_in;
            common.render.preview_frame_out = args.preview_frame_out;
        }
        common
    };

    Ok(ResolvedSingleRender {
        input,
        #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
        input_kind,
        output,
        common,
    })
}

#[cfg(feature = "markdown")]
pub(super) fn normalize_batch(
    #[allow(unused_mut)] mut args: BatchArgs,
    facts: &InvocationFacts,
) -> Result<ResolvedBatchRender, CliError> {
    let runtime_policy =
        resolve_render_runtime_policy(&args.options.graphical.parse, args.options.graphical.quiet)?;
    let resources = resolve_resource_policy(args.resources.clone())?;
    let input = resolve_native_input(args.input, facts.stdin_is_terminal, "batch")?;
    validate_theme_stdin(&input, &args.options.graphical.theme)?;
    if let Some(path) = input.file()
        && !is_native_markdown_path(path)
    {
        return Err(CliError::InvalidInput(format!(
            "batch input must be a Markdown file: {}",
            crate::error::safe_path(path)
        )));
    }

    let (source_file_name, output_dir) = match input.file() {
        Some(path) => {
            if args.stdin_file_name.is_some() {
                return Err(CliError::InvalidInput(
                    "--stdin-file-name is only valid when batch input is stdin".to_string(),
                ));
            }
            let source_file_name = path.file_name().map(PathBuf::from).ok_or_else(|| {
                CliError::InvalidInput("batch input must have a file name".to_string())
            })?;
            let output_dir = args
                .output_dir
                .unwrap_or_else(|| path.with_extension("merman"));
            (source_file_name, output_dir)
        }
        None => {
            let source_file_name = args.stdin_file_name.ok_or_else(|| {
                CliError::InvalidInput(
                    "batch stdin requires --stdin-file-name and --output-dir".to_string(),
                )
            })?;
            if source_file_name
                .parent()
                .is_some_and(|parent| !parent.as_os_str().is_empty())
            {
                return Err(CliError::InvalidInput(
                    "--stdin-file-name must be a file name without parent components".to_string(),
                ));
            }
            if !is_native_markdown_path(&source_file_name) {
                return Err(CliError::InvalidInput(
                    "--stdin-file-name must end in .md, .markdown, or .mdx".to_string(),
                ));
            }
            let output_dir = args.output_dir.ok_or_else(|| {
                CliError::InvalidInput(
                    "batch stdin requires --stdin-file-name and --output-dir".to_string(),
                )
            })?;
            (source_file_name, output_dir)
        }
    };

    let format = args.options.format.unwrap_or_default();
    let render_format = RenderFormat::from(format);
    #[cfg(feature = "outlined-svg")]
    let outlined_svg = args.options.graphical.outlines.svg_outlines;
    #[cfg(feature = "outlined-svg")]
    resolve_svg_outlines(
        outlined_svg,
        render_format,
        args.options.graphical.svg_pipeline,
        &mut args.options.graphical.render.fonts,
    )?;
    #[cfg(feature = "draw-list")]
    validate_draw_list_output_options(
        render_format,
        args.options.draw_list_expand_markers,
        &args.options.graphical,
    )?;
    validate_graphical_output_options(render_format, &args.options.graphical)?;
    let output_path = output_dir.join(&source_file_name);
    let cwd = working_directory(facts)?;
    let link_relocation = crate::markdown::MarkdownLinkRelocation::between(
        input.file().unwrap_or(&source_file_name),
        &output_path,
        cwd,
    )?;
    let output = match render_format {
        #[cfg(feature = "draw-list")]
        RenderFormat::DrawListJson => ResolvedOutput::DrawListJson {
            destination: ResolvedDestination::File(output_path),
            expand_markers: args.options.draw_list_expand_markers,
        },
        #[cfg(feature = "draw-list")]
        RenderFormat::DrawListBin => ResolvedOutput::DrawListBin {
            destination: ResolvedDestination::File(output_path),
            expand_markers: args.options.draw_list_expand_markers,
        },
        other => resolved_graphical_output(
            other,
            ResolvedDestination::File(output_path),
            &args.options.graphical,
        )?,
    };
    #[cfg(feature = "parallel-markdown")]
    let jobs = resolve_parallel_jobs(args.jobs, &resources)?;
    #[cfg(feature = "native-fonts")]
    let font_context = resolve_mermaid_font_context(
        &args.options.graphical.render.fonts,
        render_format,
        #[cfg(feature = "outlined-svg")]
        outlined_svg,
        args.options.graphical.css_file.as_deref(),
        false,
    )?;
    let common = resolve_native_common(
        &input,
        args.options.graphical,
        args.operation,
        runtime_policy,
        resources,
        cwd,
        #[cfg(feature = "native-fonts")]
        font_context,
    )?;

    Ok(ResolvedBatchRender {
        input,
        output_root: output_dir,
        output,
        link_relocation,
        common,
        #[cfg(feature = "parallel-markdown")]
        jobs,
    })
}

#[cfg(feature = "svg")]
pub(super) fn normalize_mmdc(
    args: MmdcArgs,
    facts: &InvocationFacts,
) -> Result<ResolvedMmdcRender, CliError> {
    let resources = resolve_resource_policy(args.resources.clone())?;
    let warn_on_implicit_stdin = args.input_file.is_none();
    let warn_on_implicit_output_format =
        args.output.as_deref() == Some(Path::new("-")) && args.output_format.is_none();
    // Preserve mmdc's implicit official `default` theme. Native theme selection is intentionally
    // not part of this compatibility surface.
    let parse = SourceCliArgs {
        suppress_errors: false,
        config_file: args.parse.config_file.clone(),
        runtime: args.parse.runtime.clone(),
    };
    let theme = args.parse.theme.unwrap_or_default();
    let runtime_policy = resolve_render_runtime_policy(&parse, args.quiet)?;
    #[allow(unused_mut)]
    let mut render = RenderCliArgs {
        #[cfg(feature = "native-fonts")]
        fonts: args.render.fonts.clone(),
        font_family: None,
        math_renderer: args.render.math_renderer,
        container_width: Some(args.render.container_width),
        container_height: Some(args.render.container_height),
        svg_id: args.render.svg_id.clone(),
        hand_drawn_seed: args.render.hand_drawn_seed,
    };

    let input = match args.input_file.as_deref() {
        Some(path) if path == Path::new("-") => ResolvedInput::Stdin,
        None => ResolvedInput::Stdin,
        Some(path) => ResolvedInput::File(path.to_path_buf()),
    };
    let format = infer_mmdc_format(args.output.as_deref(), args.output_format)?;
    #[cfg(feature = "outlined-svg")]
    let outlined_svg = args.outlines.svg_outlines;
    #[cfg(feature = "outlined-svg")]
    resolve_svg_outlines(outlined_svg, format, args.svg_pipeline, &mut render.fonts)?;
    let output_path = args
        .output
        .clone()
        .unwrap_or_else(|| default_mmdc_output(&input, format));
    validate_mmdc_output_path(&output_path)?;
    let destination = if output_path == Path::new("-") {
        ResolvedDestination::Stdout
    } else {
        ResolvedDestination::File(output_path)
    };
    let markdown_input = input.file().is_some_and(is_strict_markdown_path);
    #[cfg(not(feature = "markdown"))]
    if markdown_input {
        return Err(CliError::InvalidInput(
            "mmdc Markdown input requires the `markdown` feature".to_string(),
        ));
    }
    #[cfg(feature = "markdown")]
    let workflow = if markdown_input {
        ResolvedWorkflow::MarkdownBatch
    } else {
        ResolvedWorkflow::Single
    };
    let markdown_output = match &destination {
        ResolvedDestination::File(path) => is_strict_markdown_path(path),
        _ => false,
    };
    if markdown_output && !markdown_input {
        return Err(CliError::InvalidInput(
            "mmdc Markdown output requires a .md or .markdown input".to_string(),
        ));
    }
    #[cfg(feature = "markdown")]
    if !markdown_input && args.artefacts.is_some() {
        return Err(CliError::InvalidInput(
            "Markdown batch options require Markdown input".to_string(),
        ));
    }
    #[cfg(feature = "parallel-markdown")]
    if !markdown_input && args.jobs.is_some() {
        return Err(CliError::InvalidInput(
            "--jobs requires Markdown input".to_string(),
        ));
    }
    #[cfg(feature = "markdown")]
    if matches!(workflow, ResolvedWorkflow::MarkdownBatch)
        && matches!(destination, ResolvedDestination::Stdout)
    {
        return Err(CliError::InvalidInput(
            "mmdc cannot write Markdown output to stdout".to_string(),
        ));
    }
    validate_mmdc_output_options(format, &args)?;
    #[cfg(any(
        feature = "png",
        feature = "jpeg",
        feature = "pdf",
        feature = "draw-list"
    ))]
    validate_binary_stdout(format, &destination, facts)?;
    let output_is_stdout = matches!(destination, ResolvedDestination::Stdout);
    let output = resolved_mmdc_output(format, destination, &args)?;
    #[cfg(feature = "native-fonts")]
    let font_context = resolve_mermaid_font_context(
        &render.fonts,
        format,
        #[cfg(feature = "outlined-svg")]
        outlined_svg,
        args.css_file.as_deref(),
        true,
    )?;
    #[cfg(feature = "parallel-markdown")]
    let jobs = if markdown_input {
        resolve_parallel_jobs(args.jobs, &resources)?
    } else {
        1
    };
    let common = ResolvedRenderCommon {
        explain_label: args.selection.explain_layout.then(|| input.explain_label()),
        cwd: working_directory(facts)?.to_path_buf(),
        operation_timeout: args.operation.timeout_ms.map(Duration::from_millis),
        parse: resolve_parse_options(parse, Some(theme.as_str().to_owned()), runtime_policy),
        theme: NativeThemeCliArgs::default(),
        render: ResolvedRenderOptions {
            explicit_svg_pipeline: args.svg_pipeline.is_some(),
            native_math_fallback: args
                .native_math_fallback
                .map(Into::into)
                .unwrap_or_default(),
            ..resolve_layout_selection(
                args.selection,
                args.profile.selection(),
                resolve_render_options(
                    render,
                    #[cfg(feature = "native-fonts")]
                    font_context,
                ),
            )?
        },
        resources,
        mmdc_background: Some(
            args.background_color
                .clone()
                .unwrap_or_else(|| "white".to_string()),
        ),
        css_file: args.css_file.clone(),
        quiet: args.quiet || output_is_stdout,
        #[cfg(feature = "native-fonts")]
        warn_on_font_fallback: !args.quiet,
        #[cfg(feature = "icons")]
        icons: ResolvedIconSources {
            flags: IconFlagNames::MMDC,
            packages: args.icons.icon_packs.clone(),
            named_sources: args.icons.icon_packs_names_and_urls.clone(),
            #[cfg(feature = "network-icons")]
            allow_network: args.icons.allow_network,
            #[cfg(feature = "network-icons")]
            allow_private_network: args.icons.allow_private_network,
        },
    };
    let compatibility = MmdcCompatibilityInputs {
        puppeteer_config_file: args.puppeteer_config_file.clone(),
        #[cfg(feature = "markdown")]
        artefacts: args.artefacts.clone(),
    };

    Ok(ResolvedMmdcRender {
        #[cfg(feature = "markdown")]
        workflow,
        input,
        output,
        common,
        compatibility,
        warn_on_implicit_stdin,
        warn_on_implicit_output_format,
        #[cfg(feature = "parallel-markdown")]
        jobs,
    })
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
fn resolve_input_kind(
    requested: Option<RenderInputKind>,
    input: &ResolvedInput,
) -> RenderInputKind {
    requested.unwrap_or_else(|| {
        if input
            .file()
            .and_then(Path::extension)
            .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"))
        {
            RenderInputKind::Svg
        } else {
            RenderInputKind::Mermaid
        }
    })
}

#[cfg(any(feature = "svg", feature = "ascii"))]
pub(super) fn infer_native_format(
    output: Option<&Path>,
    requested: Option<RenderFormat>,
) -> Result<RenderFormat, CliError> {
    use clap::ValueEnum;

    let Some(path) = output else {
        return Ok(requested.unwrap_or_default());
    };
    let extension = path.extension();
    // ASCII and Unicode share the default filename extension .txt.
    if let Some(format) = requested
        && extension.is_some_and(|extension| extension.eq_ignore_ascii_case(format.extension()))
    {
        return Ok(format);
    }
    let inferred = extension
        .and_then(OsStr::to_str)
        .map(str::to_ascii_lowercase)
        .as_deref()
        .and_then(|ext| {
            crate::cli::render_format_spec(ext)
                .filter(|format| format.feature != "draw-list" || ext == "mdlb")
        });
    match (requested, inferred) {
        (Some(requested), Some(inferred)) if inferred.compiled() != Some(requested) => {
            let value = requested
                .to_possible_value()
                .expect("render format has a CLI value");
            Err(CliError::InvalidInput(format!(
                "--format {} conflicts with output path {}. Use a .{} file for this format.",
                value.get_name(),
                crate::error::safe_path(path),
                requested.extension()
            )))
        }
        (Some(requested), _) => Ok(requested),
        (None, Some(inferred)) => inferred.compiled().ok_or_else(|| {
            CliError::InvalidInput(format!(
                "cannot infer a compiled output format from {}: `{}` output is unavailable because this binary was built without the `{}` feature. Select a compiled format with --format <FORMAT> and a matching output extension (for example, --output diagram.svg).",
                crate::error::safe_path(path),
                inferred.canonical,
                inferred.feature
            ))
        }),
        (None, None) if extension.is_some() => Err(CliError::InvalidInput(format!(
            "cannot infer a compiled output format from {}. Select one with --format <FORMAT>.",
            crate::error::safe_path(path)
        ))),
        (None, None) => Ok(RenderFormat::default()),
    }
}

#[cfg(feature = "svg")]
fn infer_mmdc_format(
    output: Option<&Path>,
    requested: Option<MmdcOutputFormat>,
) -> Result<RenderFormat, CliError> {
    if let Some(requested) = requested {
        return Ok(match requested {
            MmdcOutputFormat::Svg => RenderFormat::Svg,
            #[cfg(feature = "png")]
            MmdcOutputFormat::Png => RenderFormat::Png,
            #[cfg(feature = "pdf")]
            MmdcOutputFormat::Pdf => RenderFormat::Pdf,
        });
    }
    let Some(output) = output.filter(|output| *output != Path::new("-")) else {
        return Ok(RenderFormat::Svg);
    };
    let Some(extension) = output.extension().and_then(OsStr::to_str) else {
        return Err(invalid_mmdc_output_extension(output));
    };
    match extension.to_ascii_lowercase().as_str() {
        "md" | "markdown" | "svg" => Ok(RenderFormat::Svg),
        #[cfg(feature = "png")]
        "png" => Ok(RenderFormat::Png),
        #[cfg(feature = "pdf")]
        "pdf" => Ok(RenderFormat::Pdf),
        _ => Err(invalid_mmdc_output_extension(output)),
    }
}

#[cfg(any(feature = "svg", feature = "ascii"))]
fn resolve_single_destination(
    output: Option<PathBuf>,
    input: &ResolvedInput,
    format: RenderFormat,
) -> ResolvedDestination {
    match output {
        Some(path) if path == Path::new("-") => ResolvedDestination::Stdout,
        Some(path) => ResolvedDestination::File(path),
        None => match input.file() {
            Some(path) => ResolvedDestination::File(path.with_extension(format.extension())),
            None => ResolvedDestination::Stdout,
        },
    }
}

#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    feature = "draw-list"
))]
fn validate_binary_stdout(
    format: RenderFormat,
    destination: &ResolvedDestination,
    facts: &InvocationFacts,
) -> Result<(), CliError> {
    if facts.stdout_is_terminal
        && matches!(destination, ResolvedDestination::Stdout)
        && format.is_binary()
    {
        return Err(CliError::InvalidInput(format!(
            "cannot write binary {} output to a terminal; use --output <file> or redirect stdout",
            format.extension()
        )));
    }
    Ok(())
}

#[cfg(any(feature = "svg", feature = "ascii"))]
fn resolved_native_output(
    format: RenderFormat,
    destination: ResolvedDestination,
    options: &NativeRenderOptions,
    facts: &InvocationFacts,
) -> Result<ResolvedOutput, CliError> {
    #[cfg(not(feature = "ascii"))]
    let _ = facts;
    match format {
        #[cfg(feature = "draw-list")]
        RenderFormat::DrawListJson => Ok(ResolvedOutput::DrawListJson {
            destination,
            expand_markers: options.draw_list_expand_markers,
        }),
        #[cfg(feature = "draw-list")]
        RenderFormat::DrawListBin => Ok(ResolvedOutput::DrawListBin {
            destination,
            expand_markers: options.draw_list_expand_markers,
        }),
        #[cfg(feature = "ascii")]
        RenderFormat::Ascii | RenderFormat::Unicode => {
            let defaults = TextOutputCliArgs::default();
            let text = options.text.as_ref().unwrap_or(&defaults);
            let mut resources = merman::ascii::AsciiResourcePolicy::default();
            if let Some(max_grid_cells) = text.ascii_max_grid_cells {
                resources
                    .apply_limit(
                        merman::ascii::AsciiResourceLimitId::MaxGridCells,
                        max_grid_cells,
                    )
                    .map_err(|error| {
                        CliError::InvalidInput(format!("invalid ASCII resource limit: {error}"))
                    })?;
            }
            let viewport = resolve_text_viewport_options(text)?;
            let render_options = resolve_text_output_options(format, text, &destination, facts)?;
            Ok(ResolvedOutput::Text(Box::new(ResolvedTextOutput {
                destination,
                options: render_options,
                resources,
                viewport,
                report: text.ascii_report,
            })))
        }
        #[cfg(feature = "svg")]
        graphical_format => {
            resolved_graphical_output(graphical_format, destination, &options.graphical)
        }
    }
}

#[cfg(feature = "svg")]
fn resolved_graphical_output(
    format: RenderFormat,
    destination: ResolvedDestination,
    options: &crate::cli::GraphicalRenderCliArgs,
) -> Result<ResolvedOutput, CliError> {
    #[cfg(feature = "outlined-svg")]
    if options.outlines.svg_outlines {
        return Ok(ResolvedOutput::OutlinedSvg { destination });
    }
    let output = match format {
        RenderFormat::Svg => ResolvedOutput::Svg {
            destination,
            pipeline: options.svg_pipeline,
        },
        #[cfg(feature = "draw-list")]
        RenderFormat::DrawListJson | RenderFormat::DrawListBin => {
            unreachable!("DrawList options are resolved before graphical output")
        }
        #[cfg(feature = "ascii")]
        RenderFormat::Ascii | RenderFormat::Unicode => {
            unreachable!("graphical output cannot use a text format")
        }
        #[cfg(feature = "png")]
        RenderFormat::Png => ResolvedOutput::Png {
            destination,
            raster: resolve_raster_options(&options.raster)?,
            embedded_images: resolve_embedded_image_options(&options.embedded_images),
        },
        #[cfg(feature = "jpeg")]
        RenderFormat::Jpeg => ResolvedOutput::Jpeg {
            destination,
            raster: ResolvedRasterOptions {
                jpeg_quality: options.jpeg_quality,
                ..resolve_raster_options(&options.raster)?
            },
            embedded_images: resolve_embedded_image_options(&options.embedded_images),
        },
        #[cfg(feature = "pdf")]
        RenderFormat::Pdf => ResolvedOutput::Pdf {
            destination,
            options: resolve_pdf_options(&options.pdf),
            embedded_images: resolve_embedded_image_options(&options.embedded_images),
            mmdc_fit_width_px: None,
        },
    };
    Ok(output)
}

#[cfg(feature = "ascii")]
pub(super) fn resolve_text_output_options(
    format: RenderFormat,
    args: &TextOutputCliArgs,
    destination: &ResolvedDestination,
    facts: &InvocationFacts,
) -> Result<merman::ascii::AsciiRenderOptions, CliError> {
    let mut options = match format {
        RenderFormat::Ascii => merman::ascii::AsciiRenderOptions::ascii(),
        RenderFormat::Unicode => merman::ascii::AsciiRenderOptions::unicode(),
        #[cfg(feature = "svg")]
        _ => unreachable!("text options are resolved only for text output"),
    };
    options.layout_profile = resolve_text_layout_profile(args);
    options.graph_presentation = match args.ascii_graph_presentation {
        TextGraphPresentation::Strict => merman::ascii::AsciiGraphPresentation::Strict,
        TextGraphPresentation::Adaptive => merman::ascii::AsciiGraphPresentation::Adaptive,
    };
    options.graph_routing_space = match args.ascii_graph_routing_space {
        TextGraphRoutingSpace::Expand => merman::ascii::AsciiGraphRoutingSpace::Expand,
        TextGraphRoutingSpace::Fixed => merman::ascii::AsciiGraphRoutingSpace::Fixed,
    };
    if let Some(charset) = args.ascii_charset {
        options.charset = match charset {
            TextCharset::Ascii => merman::ascii::AsciiCharset::Ascii,
            TextCharset::Unicode => merman::ascii::AsciiCharset::Unicode,
        };
    }
    if let Some(profile) = args.ascii_width_profile {
        options.terminal_width_profile = match profile {
            TextWidthProfile::Unicode => merman::ascii::TerminalWidthProfile::Unicode,
            TextWidthProfile::Cjk => merman::ascii::TerminalWidthProfile::Cjk,
        };
    }
    if let Some(padding) = args.ascii_node_padding {
        options = options.with_node_padding(padding);
    }
    if let Some(padding) = args.ascii_node_padding_x {
        options = options.with_node_padding_x(padding);
    }
    if let Some(padding) = args.ascii_node_padding_y {
        options = options.with_node_padding_y(padding);
    }
    if let Some(padding) = args.ascii_graph_padding_x {
        options = options.with_graph_padding_x(padding);
    }
    if let Some(padding) = args.ascii_graph_padding_y {
        options = options.with_graph_padding_y(padding);
    }
    if let Some(width) = args.ascii_flowchart_wrap_width {
        options = options.with_flowchart_node_label_wrap_width(width);
    }
    if let Some(direction) = args.ascii_direction {
        options.default_direction = match direction {
            TextDirection::LeftRight => merman::ascii::AsciiDirection::LeftRight,
            TextDirection::TopDown => merman::ascii::AsciiDirection::TopDown,
        };
    }
    options.color_mode = resolve_text_color_mode(args, destination, facts)?;
    options.sequence_mirror_actors = args.sequence_mirror_actors;
    if let Some(height) = args.xychart_vertical_plot_height {
        options.xychart_vertical_plot_height = height;
    }
    if let Some(width) = args.xychart_category_band_width {
        options.xychart_category_band_width = width;
    }
    if let Some(width) = args.xychart_horizontal_plot_width {
        options.xychart_horizontal_plot_width = width;
    }
    options
        .validate()
        .map_err(|error| CliError::InvalidInput(format!("invalid ASCII options: {error}")))?;
    Ok(options)
}

#[cfg(feature = "ascii")]
fn resolve_text_color_mode(
    args: &TextOutputCliArgs,
    destination: &ResolvedDestination,
    facts: &InvocationFacts,
) -> Result<merman::ascii::AsciiColorMode, CliError> {
    if args.ascii_report {
        return match args.ascii_color {
            None | Some(TextColorMode::Plain | TextColorMode::Auto) => {
                Ok(merman::ascii::AsciiColorMode::Plain)
            }
            Some(
                TextColorMode::Ansi16
                | TextColorMode::Ansi256
                | TextColorMode::Truecolor
                | TextColorMode::Html,
            ) => Err(CliError::AsciiReportRequiresPlain),
        };
    }

    let color_mode = match args.ascii_color.unwrap_or(TextColorMode::Plain) {
        TextColorMode::Auto => resolve_auto_text_color(facts, destination),
        explicit => explicit,
    };
    Ok(match color_mode {
        TextColorMode::Plain => merman::ascii::AsciiColorMode::Plain,
        TextColorMode::Ansi16 => merman::ascii::AsciiColorMode::Ansi16,
        TextColorMode::Ansi256 => merman::ascii::AsciiColorMode::Ansi256,
        TextColorMode::Truecolor => merman::ascii::AsciiColorMode::TrueColor,
        TextColorMode::Html => merman::ascii::AsciiColorMode::Html,
        TextColorMode::Auto => unreachable!("automatic text color is resolved above"),
    })
}

#[cfg(feature = "ascii")]
pub(super) fn resolve_text_viewport_options(
    args: &TextOutputCliArgs,
) -> Result<merman::ascii::AsciiViewportPolicy, CliError> {
    let overflow = match args.ascii_overflow {
        crate::cli::TextOverflowPolicy::Allow => merman::ascii::OverflowPolicy::Allow,
        crate::cli::TextOverflowPolicy::Fallback => merman::ascii::OverflowPolicy::Fallback,
        crate::cli::TextOverflowPolicy::Error => merman::ascii::OverflowPolicy::Error,
    };
    let mut viewport = merman::ascii::AsciiViewportPolicy::default().overflow(overflow);
    if let Some(max_width) = args.ascii_max_width {
        viewport = viewport.max_width(max_width);
    }
    if args.ascii_trim_trailing_spaces {
        viewport = viewport.trim(merman::ascii::AsciiTrimPolicy::TrimTrailingSpaces);
    }
    viewport
        .validate()
        .map_err(|error| CliError::InvalidInput(format!("invalid ASCII viewport: {error}")))?;
    Ok(viewport)
}

#[cfg(feature = "ascii")]
fn resolve_text_layout_profile(args: &TextOutputCliArgs) -> merman::ascii::AsciiLayoutProfile {
    match args.ascii_layout_profile {
        TextLayoutProfile::Canonical => merman::ascii::AsciiLayoutProfile::Canonical,
        TextLayoutProfile::Compact => merman::ascii::AsciiLayoutProfile::Compact,
        TextLayoutProfile::Auto => merman::ascii::AsciiLayoutProfile::Auto,
    }
}

#[cfg(feature = "ascii")]
pub(super) fn resolve_auto_text_color(
    facts: &InvocationFacts,
    destination: &ResolvedDestination,
) -> crate::cli::TextColorMode {
    use crate::cli::TextColorMode;

    if facts.color.no_color {
        return TextColorMode::Plain;
    }

    let colorterm = facts
        .color
        .colorterm
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let term = facts
        .color
        .term
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let truecolor = colorterm.contains("truecolor") || colorterm.contains("24bit");

    if facts.color.force_color {
        return if truecolor {
            TextColorMode::Truecolor
        } else {
            TextColorMode::Ansi256
        };
    }

    if !matches!(destination, ResolvedDestination::Stdout) || !facts.stdout_is_terminal {
        return TextColorMode::Plain;
    }

    if truecolor {
        TextColorMode::Truecolor
    } else if term.contains("256color") {
        TextColorMode::Ansi256
    } else if !term.is_empty() && term != "dumb" {
        TextColorMode::Ansi16
    } else if term.is_empty() && facts.color.windows_vt && facts.color.wt_session {
        TextColorMode::Truecolor
    } else if term.is_empty() && facts.color.windows_vt {
        TextColorMode::Ansi256
    } else {
        TextColorMode::Plain
    }
}

#[cfg(feature = "svg")]
fn resolved_mmdc_output(
    format: RenderFormat,
    destination: ResolvedDestination,
    args: &MmdcArgs,
) -> Result<ResolvedOutput, CliError> {
    #[cfg(feature = "outlined-svg")]
    if args.outlines.svg_outlines {
        return Ok(ResolvedOutput::OutlinedSvg { destination });
    }
    let output = match format {
        RenderFormat::Svg => ResolvedOutput::Svg {
            destination,
            pipeline: args.svg_pipeline,
        },
        #[cfg(feature = "ascii")]
        RenderFormat::Ascii | RenderFormat::Unicode => unreachable!("mmdc has no text output"),
        #[cfg(feature = "draw-list")]
        RenderFormat::DrawListJson | RenderFormat::DrawListBin => {
            unreachable!("mmdc has no DrawList output")
        }
        #[cfg(feature = "png")]
        RenderFormat::Png => ResolvedOutput::Png {
            destination,
            raster: resolve_raster_options(&args.raster)?,
            embedded_images: resolve_embedded_image_options(&args.embedded_images),
        },
        #[cfg(feature = "jpeg")]
        RenderFormat::Jpeg => unreachable!("mmdc has no JPEG output"),
        #[cfg(feature = "pdf")]
        RenderFormat::Pdf => ResolvedOutput::Pdf {
            destination,
            options: resolve_pdf_options(&args.pdf),
            embedded_images: resolve_embedded_image_options(&args.embedded_images),
            mmdc_fit_width_px: resolve_mmdc_pdf_fit_width(args)?,
        },
    };
    Ok(output)
}

#[cfg(feature = "pdf")]
fn resolve_mmdc_pdf_fit_width(args: &MmdcArgs) -> Result<Option<f32>, CliError> {
    if !args.pdf_fit {
        return Ok(None);
    }
    let width = args.render.container_width as f32;
    if !(width.is_finite() && width > 0.0) {
        return Err(CliError::InvalidInput(
            "PDF viewport width is outside the supported numeric range".to_string(),
        ));
    }
    Ok(Some(width))
}

#[cfg(feature = "svg")]
impl ResolvedRenderOptions {
    pub(crate) fn svg_profile(&self) -> crate::cli::SvgProfileKind {
        if self.compatibility_policy.is_mermaid_12() {
            crate::cli::SvgProfileKind::Parity
        } else {
            self.requested_svg_profile
        }
    }
}

#[cfg(feature = "svg")]
fn resolve_layout_selection(
    selection: crate::cli::LayoutSelectionArgs,
    profile: crate::cli::SvgProfileKind,
    mut render: ResolvedRenderOptions,
) -> Result<ResolvedRenderOptions, CliError> {
    use crate::cli::SvgProfileKind;

    render.compatibility_policy = selection.compat.unwrap_or_default();
    if render.compatibility_policy.is_mermaid_12() && profile == SvgProfileKind::Compact {
        return Err(CliError::InvalidInput(
            "--compat mermaid12 cannot be combined with --svg-profile compact".to_owned(),
        ));
    }
    render.requested_svg_profile = profile;
    render.layout_backend = selection.layout;
    render.prefer_shoal =
        (selection.prefer_shoal || selection.no_prefer_shoal).then_some(selection.prefer_shoal);
    Ok(render)
}

#[cfg(any(feature = "svg", feature = "ascii"))]
fn resolve_native_common(
    input: &ResolvedInput,
    options: crate::cli::GraphicalRenderCliArgs,
    operation: crate::cli::OperationCliArgs,
    runtime_policy: RuntimePolicy,
    resources: ResolvedResourcePolicy,
    cwd: &Path,
    #[cfg(feature = "native-fonts")] font_context: ResolvedFontContext,
) -> Result<ResolvedRenderCommon, CliError> {
    let crate::cli::GraphicalRenderCliArgs {
        selection,
        #[cfg(feature = "svg")]
        profile,
        #[cfg(feature = "svg")]
        svg_pipeline,
        #[cfg(feature = "svg")]
        css_file,
        #[cfg(feature = "svg")]
        native_math_fallback,
        #[cfg(feature = "svg")]
        quiet,
        #[cfg(feature = "icons")]
        icons,
        parse,
        theme,
        #[cfg(feature = "svg")]
        render,
        ..
    } = options;
    if theme.appearance.is_some()
        && !matches!(
            &theme.theme,
            Some(crate::theme::ThemeInput::Preset(_) | crate::theme::ThemeInput::Document(_))
        )
    {
        return Err(CliError::InvalidInput(
            "--appearance requires --theme with a Merman preset or Theme v2 JSON document"
                .to_owned(),
        ));
    }
    crate::theme::validate_bare_document_name(&theme, cwd)?;
    let mut parse = resolve_parse_options(parse, None, runtime_policy);
    if let Some(crate::theme::ThemeInput::Mermaid(id)) = &theme.theme {
        parse.theme = Some((*id).to_owned());
        parse.theme_precedence = Some(theme.theme_precedence);
    }
    Ok(ResolvedRenderCommon {
        explain_label: selection.explain_layout.then(|| input.explain_label()),
        cwd: cwd.to_path_buf(),
        operation_timeout: operation.timeout_ms.map(Duration::from_millis),
        parse,
        theme,
        #[cfg(feature = "svg")]
        render: ResolvedRenderOptions {
            explicit_svg_pipeline: svg_pipeline.is_some(),
            native_math_fallback: native_math_fallback.map(Into::into).unwrap_or_default(),
            ..resolve_layout_selection(
                selection,
                profile.selection(),
                resolve_render_options(
                    render,
                    #[cfg(feature = "native-fonts")]
                    font_context,
                ),
            )?
        },
        resources,
        #[cfg(feature = "svg")]
        mmdc_background: None,
        #[cfg(feature = "svg")]
        css_file,
        #[cfg(feature = "svg")]
        quiet,
        #[cfg(feature = "native-fonts")]
        warn_on_font_fallback: !quiet,
        #[cfg(feature = "icons")]
        icons: ResolvedIconSources {
            flags: IconFlagNames::default(),
            packages: icons.icon_packs,
            named_sources: icons.icon_packs_names_and_urls,
            #[cfg(feature = "network-icons")]
            allow_network: icons.allow_network,
            #[cfg(feature = "network-icons")]
            allow_private_network: icons.allow_private_network,
        },
    })
}

#[cfg(any(feature = "svg", feature = "ascii"))]
pub(super) fn resolve_parse_options(
    args: SourceCliArgs,
    theme: Option<String>,
    runtime_policy: RuntimePolicy,
) -> ResolvedParseOptions {
    ResolvedParseOptions {
        suppress_errors: args.suppress_errors,
        config_file: args.config_file,
        theme,
        theme_precedence: None,
        runtime: ResolvedRuntimeOptions { runtime_policy },
    }
}

#[cfg(feature = "svg")]
pub(super) fn resolve_render_options(
    args: RenderCliArgs,
    #[cfg(feature = "native-fonts")] font_context: ResolvedFontContext,
) -> ResolvedRenderOptions {
    ResolvedRenderOptions {
        requested_svg_profile: Default::default(),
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
        fonts: args.fonts,
        #[cfg(feature = "native-fonts")]
        font_context,
        font_family: args.font_family,
        math_renderer: args.math_renderer,
        adaptation: merman::svg::LayoutAdaptation::None,
        container_width: args.container_width,
        container_height: args.container_height,
        svg_id: args.svg_id,
        hand_drawn_seed: args.hand_drawn_seed,
    }
}

#[cfg(feature = "native-fonts")]
fn resolve_render_font_context(
    args: &crate::cli::FontCliArgs,
    format: RenderFormat,
    outlined_svg: bool,
    css_file: Option<&Path>,
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))] raw_svg: bool,
) -> Result<ResolvedFontContext, CliError> {
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    if raw_svg {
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
        let use_system = args.system.map_or_else(
            || args.sources.is_empty(),
            |mode| mode != FontSystemKind::Off,
        );
        return Ok(ResolvedFontContext::RawSvg { use_system });
    }
    resolve_mermaid_font_context_inner(args, format, outlined_svg, css_file, false)
}

#[cfg(feature = "native-fonts")]
pub(crate) fn resolve_mermaid_font_context(
    args: &crate::cli::FontCliArgs,
    format: RenderFormat,
    #[cfg(feature = "outlined-svg")] outlined_svg: bool,
    css_file: Option<&Path>,
    mmdc_compat: bool,
) -> Result<ResolvedFontContext, CliError> {
    #[cfg(not(feature = "outlined-svg"))]
    let outlined_svg = false;
    resolve_mermaid_font_context_inner(args, format, outlined_svg, css_file, mmdc_compat)
}

#[cfg(feature = "native-fonts")]
fn resolve_mermaid_font_context_inner(
    args: &crate::cli::FontCliArgs,
    format: RenderFormat,
    outlined_svg: bool,
    css_file: Option<&Path>,
    mmdc_compat: bool,
) -> Result<ResolvedFontContext, CliError> {
    use crate::cli::{FontMeasurementKind, FontSystemKind};

    #[cfg(feature = "ascii")]
    if format.is_text() {
        return if args == &crate::cli::FontCliArgs::default() {
            Ok(ResolvedFontContext::None)
        } else {
            Err(CliError::InvalidInput(
                "native font options require SVG, PNG, JPEG, or PDF output".to_string(),
            ))
        };
    }

    let deterministic_default = format == RenderFormat::Svg && !outlined_svg;
    #[cfg(feature = "draw-list")]
    let deterministic_default = deterministic_default
        || matches!(
            format,
            RenderFormat::DrawListJson | RenderFormat::DrawListBin
        );
    let explicit = !args.sources.is_empty();
    let automatic = !deterministic_default && !explicit && args.measurement.is_none();
    let requested_system = args.system.filter(|kind| *kind != FontSystemKind::Off);
    let native_requested = args.measurement == Some(FontMeasurementKind::Native)
        || (!deterministic_default && args.measurement.is_none() && cfg!(feature = "system-fonts"));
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
        if !deterministic_default && args.system == Some(FontSystemKind::Off) {
            return Err(CliError::InvalidInput(
                "--font-system off requires explicit fonts for encoded output; provide --font-file or --font-dir".to_string(),
            ));
        }
    } else {
        let use_system = requested_system.is_some()
            || (!explicit
                && native_requested
                && args.system != Some(FontSystemKind::Off)
                && cfg!(feature = "system-fonts"));
        if explicit || use_system {
            if outlined_svg && css_file.is_some() {
                return Err(CliError::InvalidInput(
                    "--svg-outlines cannot use --css-file after text layout; configure typography through Mermaid configuration".to_owned(),
                ));
            }
            if !automatic && css_file.is_some() {
                return Err(CliError::InvalidInput(
                    "native text measurement does not support --css-file (post-layout styling); configure typography through Mermaid configuration, or use --font-measurement deterministic without font sources".to_string(),
                ));
            }
            return Ok(ResolvedFontContext::Mermaid {
                use_system,
                automatic,
            });
        }
        if args.system == Some(FontSystemKind::Off) && (!deterministic_default || native_requested)
        {
            return Err(CliError::InvalidInput(
                "--font-system off leaves no fonts for native measurement or encoded painting; provide --font-file or --font-dir, or use --font-measurement deterministic for Mermaid SVG output".to_string(),
            ));
        }
        if native_requested {
            return Err(CliError::InvalidInput(
                "missing capability: system-fonts; --font-measurement native requires --font-file or --font-dir in this CLI build".to_string(),
            ));
        }
    }
    // mmdc historically accepts this budget with its default deterministic SVG output.
    if args.max_bytes.is_some()
        && !(mmdc_compat && deterministic_default && args.measurement.is_none())
    {
        return Err(CliError::InvalidInput(
            "--font-max-bytes requires a native font context. Select --font-measurement native or provide --font-file or --font-dir, or omit the budget for deterministic measurement.".to_owned(),
        ));
    }
    Ok(ResolvedFontContext::None)
}

#[cfg(any(feature = "png", feature = "jpeg"))]
fn resolve_raster_options(args: &RasterCliArgs) -> Result<ResolvedRasterOptions, CliError> {
    if args.raster_unbounded
        && (args.raster_max_width.is_some()
            || args.raster_max_height.is_some()
            || args.raster_max_pixels.is_some())
    {
        return Err(CliError::InvalidInput(
            "--raster-unbounded cannot be combined with --raster-max-* limits".to_string(),
        ));
    }
    Ok(ResolvedRasterOptions {
        scale: args.scale.unwrap_or(1.0),
        #[cfg(feature = "jpeg")]
        jpeg_quality: None,
        fit_width: args.raster_fit_width,
        fit_height: args.raster_fit_height,
        max_width: args.raster_max_width,
        max_height: args.raster_max_height,
        max_pixels: args.raster_max_pixels,
        unbounded: args.raster_unbounded,
    })
}

#[cfg(feature = "pdf")]
const fn resolve_pdf_options(args: &PdfCliArgs) -> ResolvedPdfOptions {
    ResolvedPdfOptions {
        filter_scale: args.filter_scale,
        max_filter_image_pixels: args.max_filter_image_pixels,
        filter_images_unbounded: args.filter_images_unbounded,
    }
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
const fn resolve_embedded_image_options(
    args: &EmbeddedImageCliArgs,
) -> ResolvedEmbeddedImageOptions {
    ResolvedEmbeddedImageOptions {
        max_bytes_per_image: args.max_image_bytes,
        max_total_bytes: args.max_total_bytes,
        max_pixels_per_image: args.max_image_pixels,
        max_total_pixels: args.max_total_pixels,
        unbounded: args.embedded_images_unbounded,
    }
}

#[cfg(feature = "svg")]
fn validate_mmdc_output_options(format: RenderFormat, args: &MmdcArgs) -> Result<(), CliError> {
    if args.svg_pipeline.is_some() && format != RenderFormat::Svg {
        return Err(CliError::InvalidInput(
            "--svg-pipeline is only valid with SVG output".to_string(),
        ));
    }

    #[cfg(feature = "png")]
    {
        let custom_raster_limits = args.raster.raster_fit_width.is_some()
            || args.raster.raster_fit_height.is_some()
            || args.raster.raster_max_width.is_some()
            || args.raster.raster_max_height.is_some()
            || args.raster.raster_max_pixels.is_some()
            || args.raster.raster_unbounded;
        if custom_raster_limits && format != RenderFormat::Png {
            return Err(CliError::InvalidInput(
                "Merman raster limit options require PNG output".to_string(),
            ));
        }
    }

    #[cfg(feature = "pdf")]
    {
        let pdf_is_configured = args.pdf.filter_scale.is_some()
            || args.pdf.max_filter_image_pixels.is_some()
            || args.pdf.filter_images_unbounded;
        if pdf_is_configured && format != RenderFormat::Pdf {
            return Err(CliError::InvalidInput(
                "Merman PDF options require PDF output".to_string(),
            ));
        }
    }

    #[cfg(any(feature = "png", feature = "pdf"))]
    {
        let embedded_is_configured = embedded_image_options_are_configured(&args.embedded_images);
        if embedded_is_configured && !format.requires_svg_encoding() {
            return Err(CliError::InvalidInput(
                "embedded-image options require PNG or PDF output".to_string(),
            ));
        }
    }

    Ok(())
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
fn embedded_image_options_are_configured(args: &EmbeddedImageCliArgs) -> bool {
    args.max_image_bytes.is_some()
        || args.max_total_bytes.is_some()
        || args.max_image_pixels.is_some()
        || args.max_total_pixels.is_some()
        || args.embedded_images_unbounded
}

#[cfg(feature = "draw-list")]
fn validate_draw_list_output_options(
    format: RenderFormat,
    expand_markers: bool,
    graphical: &crate::cli::GraphicalRenderCliArgs,
) -> Result<(), CliError> {
    if matches!(
        format,
        RenderFormat::DrawListJson | RenderFormat::DrawListBin
    ) {
        if graphical.css_file.is_some() || graphical.render.svg_id.is_some() {
            let name = match format {
                RenderFormat::DrawListJson => "draw-list-json",
                RenderFormat::DrawListBin => "draw-list-bin",
                _ => unreachable!(),
            };
            return Err(CliError::InvalidInput(format!(
                "--css-file and --svg-id are unavailable with --format {name}"
            )));
        }
    } else if expand_markers {
        return Err(CliError::InvalidInput(
            "--draw-list-expand-markers requires --format draw-list-json or --format draw-list-bin"
                .to_owned(),
        ));
    }
    Ok(())
}

#[cfg(any(feature = "svg", feature = "ascii"))]
fn validate_native_output_options(
    format: RenderFormat,
    options: &NativeRenderOptions,
) -> Result<(), CliError> {
    #[cfg(feature = "draw-list")]
    validate_draw_list_output_options(
        format,
        options.draw_list_expand_markers,
        &options.graphical,
    )?;
    validate_graphical_output_options(format, &options.graphical)?;

    #[cfg(feature = "ascii")]
    if options.text.is_some() && !format.is_text() {
        return Err(CliError::InvalidInput(
            "text output options require --format ascii or --format unicode".to_string(),
        ));
    }

    Ok(())
}

#[cfg(any(feature = "svg", feature = "ascii"))]
fn validate_graphical_output_options(
    format: RenderFormat,
    options: &crate::cli::GraphicalRenderCliArgs,
) -> Result<(), CliError> {
    #[cfg(all(feature = "svg", feature = "ascii"))]
    if format.is_text()
        && (options.selection.layout.is_some() || options.selection.compat.is_some())
    {
        return Err(CliError::InvalidInput(
            "--layout and --compat require graphical output".to_owned(),
        ));
    }
    #[cfg(not(feature = "svg"))]
    let _ = options;

    #[cfg(feature = "jpeg")]
    if format == RenderFormat::Jpeg {
        if options
            .theme
            .background
            .is_some_and(|color| color.channels()[3] < 255)
        {
            return Err(CliError::JpegTransparentBackground);
        }
    } else if options.jpeg_quality.is_some() {
        return Err(CliError::InvalidInput(
            "--jpeg-quality requires --format jpg".to_owned(),
        ));
    }

    #[cfg(any(feature = "png", feature = "jpeg"))]
    {
        let raster_is_configured = options.raster.scale.is_some()
            || options.raster.raster_fit_width.is_some()
            || options.raster.raster_fit_height.is_some()
            || options.raster.raster_max_width.is_some()
            || options.raster.raster_max_height.is_some()
            || options.raster.raster_max_pixels.is_some()
            || options.raster.raster_unbounded;
        let raster_format = match format {
            #[cfg(feature = "png")]
            RenderFormat::Png => true,
            #[cfg(feature = "jpeg")]
            RenderFormat::Jpeg => true,
            _ => false,
        };
        if raster_is_configured && !raster_format {
            return Err(CliError::InvalidInput(
                "raster options require --format png or --format jpg".to_string(),
            ));
        }
    }

    #[cfg(feature = "pdf")]
    {
        let pdf_is_configured = options.pdf.filter_scale.is_some()
            || options.pdf.max_filter_image_pixels.is_some()
            || options.pdf.filter_images_unbounded;
        if pdf_is_configured && format != RenderFormat::Pdf {
            use clap::ValueEnum;
            let value = format
                .to_possible_value()
                .expect("render format has a CLI value");
            return Err(CliError::InvalidInput(format!(
                "--pdf-filter-scale and other PDF options are not valid with --format {}",
                value.get_name()
            )));
        }
    }

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    {
        let embedded_is_configured =
            embedded_image_options_are_configured(&options.embedded_images);
        if embedded_is_configured && !format.requires_svg_encoding() {
            return Err(CliError::InvalidInput(
                "embedded-image options require PNG, JPEG, or PDF output".to_string(),
            ));
        }
    }

    #[cfg(feature = "svg")]
    if options.svg_pipeline.is_some() && format != RenderFormat::Svg {
        return Err(CliError::InvalidInput(
            "--svg-pipeline is only valid with --format svg".to_string(),
        ));
    }

    #[cfg(feature = "ascii")]
    if format.is_text() {
        #[cfg(feature = "svg")]
        if options.theme.background.is_some() {
            return Err(CliError::InvalidInput(
                "--background requires SVG-based output".to_string(),
            ));
        }
        #[cfg(feature = "svg")]
        if options.css_file.is_some() {
            return Err(CliError::InvalidInput(
                "--css-file requires SVG-based output".to_string(),
            ));
        }
        #[cfg(feature = "svg")]
        if options.render.font_family.is_some() {
            return Err(CliError::InvalidInput(
                "--font-family requires SVG-based output".to_owned(),
            ));
        }
        #[cfg(feature = "svg")]
        if options.selection.prefer_shoal
            || options.selection.no_prefer_shoal
            || options.profile.svg_profile.is_some()
            || options.profile.fast
            || options.render.math_renderer.is_some()
            || options.native_math_fallback.is_some()
            || options.render.container_width.is_some()
            || options.render.container_height.is_some()
            || options.render.svg_id.is_some()
            || options.render.hand_drawn_seed.is_some()
        {
            return Err(CliError::InvalidInput(
                "SVG renderer options are not valid with text output".to_string(),
            ));
        }
        #[cfg(feature = "icons")]
        if !options.icons.icon_packs.is_empty()
            || !options.icons.icon_packs_names_and_urls.is_empty()
            || {
                #[cfg(feature = "network-icons")]
                {
                    options.icons.allow_network || options.icons.allow_private_network
                }
                #[cfg(not(feature = "network-icons"))]
                {
                    false
                }
            }
        {
            return Err(CliError::InvalidInput(
                "icon packs are not valid with text output".to_string(),
            ));
        }
    }

    Ok(())
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
fn validate_raw_svg_options(options: &crate::cli::GraphicalRenderCliArgs) -> Result<(), CliError> {
    if options.parse.suppress_errors
        || options.selection.layout.is_some()
        || options.selection.prefer_shoal
        || options.selection.no_prefer_shoal
        || options.selection.compat.is_some()
        || options.parse.config_file.is_some()
        || runtime_options_are_configured(&options.parse.runtime)
    {
        return Err(CliError::InvalidInput(
            "Mermaid parsing, configuration, and runtime options are not valid with SVG input"
                .to_string(),
        ));
    }
    if options.theme.theme.is_some()
        || options.theme.appearance.is_some()
        || options.theme.theme_precedence != merman::theme::ThemePrecedence::Host
        || options.render.font_family.is_some()
        || options.render.math_renderer.is_some()
        || options.render.container_width.is_some()
        || options.render.container_height.is_some()
        || options.render.svg_id.is_some()
        || options.render.hand_drawn_seed.is_some()
    {
        return Err(CliError::InvalidInput(
            "Mermaid renderer options are not valid with SVG input".to_string(),
        ));
    }
    #[cfg(feature = "icons")]
    if !options.icons.icon_packs.is_empty()
        || !options.icons.icon_packs_names_and_urls.is_empty()
        || {
            #[cfg(feature = "network-icons")]
            {
                options.icons.allow_network || options.icons.allow_private_network
            }
            #[cfg(not(feature = "network-icons"))]
            {
                false
            }
        }
    {
        return Err(CliError::InvalidInput(
            "icon packs are not valid with SVG input".to_string(),
        ));
    }
    Ok(())
}

#[cfg(any(feature = "svg", feature = "ascii"))]
pub(super) fn validate_theme_stdin(
    input: &ResolvedInput,
    theme: &NativeThemeCliArgs,
) -> Result<(), CliError> {
    if matches!(input, ResolvedInput::Stdin)
        && matches!(
            theme.theme,
            Some(crate::theme::ThemeInput::Document(ResolvedInput::Stdin))
        )
    {
        return Err(CliError::InvalidInput(
            "--theme - and the diagram or Markdown input cannot both read from stdin".to_owned(),
        ));
    }
    Ok(())
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
pub(super) fn runtime_options_are_configured(options: &RuntimeCliArgs) -> bool {
    *options != RuntimeCliArgs::default()
}

#[cfg(feature = "svg")]
fn is_strict_markdown_path(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("md") || extension.eq_ignore_ascii_case("markdown")
    })
}

#[cfg(feature = "svg")]
fn validate_mmdc_output_path(path: &Path) -> Result<(), CliError> {
    if path == Path::new("-") {
        return Ok(());
    }
    infer_mmdc_format(Some(path), None).map(|_| ())
}

#[cfg(feature = "svg")]
fn invalid_mmdc_output_extension(path: &Path) -> CliError {
    if let Some(format) = path
        .extension()
        .and_then(OsStr::to_str)
        .map(str::to_ascii_lowercase)
        .as_deref()
        .and_then(crate::cli::native_only_render_format)
    {
        if format.compiled().is_some() {
            return CliError::InvalidInput(format!(
                "`mmdc` does not support .{} output; use `merman-cli render -f {} ...`",
                format.canonical, format.canonical
            ));
        }
        return CliError::InvalidInput(format!(
            "`mmdc` does not support .{} output, and native `{}` output is unavailable because this binary was built without the `{}` feature",
            format.canonical, format.canonical, format.feature
        ));
    }
    CliError::InvalidInput(
        "Output file must end with .md, .markdown, or a compiled SVG/PNG/PDF extension".to_string(),
    )
}

#[cfg(feature = "svg")]
fn default_mmdc_output(input: &ResolvedInput, format: RenderFormat) -> PathBuf {
    match input.file() {
        Some(path) => {
            let mut output = path.as_os_str().to_os_string();
            output.push(".");
            output.push(format.extension());
            PathBuf::from(output)
        }
        None => PathBuf::from(format!("out.{}", format.extension())),
    }
}

#[cfg(feature = "parallel-markdown")]
pub(super) fn resolve_parallel_jobs(
    requested: Option<usize>,
    resources: &ResolvedResourcePolicy,
) -> Result<usize, CliError> {
    let batch = resources.batch();
    let jobs = requested.unwrap_or(batch.default_jobs);
    if jobs > batch.max_jobs {
        return Err(CliError::InvalidInput(format!(
            "--jobs {jobs} exceeds the resolved maximum of {} for the {} profile",
            batch.max_jobs,
            resources.profile()
        )));
    }
    Ok(jobs)
}

#[cfg(all(test, feature = "svg"))]
mod tests {
    use super::*;

    #[test]
    fn default_mmdc_output_appends_extension_for_utf8_and_stdin() {
        assert_eq!(
            default_mmdc_output(&ResolvedInput::Stdin, RenderFormat::Svg),
            PathBuf::from("out.svg")
        );
        assert_eq!(
            default_mmdc_output(
                &ResolvedInput::File(PathBuf::from("diagram.mmd")),
                RenderFormat::Svg,
            ),
            PathBuf::from("diagram.mmd.svg")
        );
    }

    #[cfg(unix)]
    #[test]
    fn default_mmdc_output_preserves_non_utf8_unix_paths() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let raw = PathBuf::from(OsStr::from_bytes(b"dir/diagram-\xff.mmd"));
        let out = default_mmdc_output(&ResolvedInput::File(raw), RenderFormat::Svg);
        assert_eq!(out.as_os_str().as_bytes(), b"dir/diagram-\xff.mmd.svg");
    }

    #[cfg(windows)]
    #[test]
    fn default_mmdc_output_preserves_ill_formed_utf16_windows_paths() {
        use std::ffi::OsString;
        use std::os::windows::ffi::{OsStrExt, OsStringExt};

        // Contains an unpaired UTF-16 high surrogate (0xD800) that `to_string_lossy` would replace.
        let wide: Vec<u16> = vec![
            b'd' as u16,
            b'i' as u16,
            b'a' as u16,
            0xD800,
            b'.' as u16,
            b'm' as u16,
            b'm' as u16,
            b'd' as u16,
        ];
        let raw = PathBuf::from(OsString::from_wide(&wide));
        let out = default_mmdc_output(&ResolvedInput::File(raw), RenderFormat::Svg);
        let mut expected = wide;
        expected.extend(".svg".encode_utf16());
        let actual: Vec<u16> = out.as_os_str().encode_wide().collect();
        assert_eq!(actual, expected);
    }
}
