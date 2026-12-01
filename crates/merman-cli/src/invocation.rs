#[cfg(feature = "markdown")]
use crate::cli::BatchArgs;
#[cfg(feature = "shell-completions")]
use crate::cli::CompletionArgs;
#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
use crate::cli::EmbeddedImageCliArgs;
#[cfg(feature = "fixes")]
use crate::cli::FixArgs;
#[cfg(feature = "pdf")]
use crate::cli::PdfCliArgs;
#[cfg(any(feature = "png", feature = "jpeg"))]
use crate::cli::RasterCliArgs;
#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
use crate::cli::RenderInputKind;
#[cfg(any(
    feature = "png",
    feature = "jpeg",
    feature = "pdf",
    all(
        feature = "system-clock",
        feature = "system-timezone",
        feature = "system-random"
    )
))]
use crate::cli::RuntimePolicyKind;
use crate::cli::{
    CapabilitiesArgs, Cli, DetectArgs, ParseArgs, ParseCliArgs, RawCommand, ResourceCliArgs,
    RuntimeCliArgs,
};
#[cfg(feature = "svg")]
use crate::cli::{LayoutArgs, MmdcArgs, MmdcOutputFormat, RenderCliArgs, ThemeCommand};
#[cfg(feature = "analysis")]
use crate::cli::{LintArgs, LintRulesArgs};
#[cfg(any(feature = "svg", feature = "ascii"))]
use crate::cli::{
    NativeRenderOptions, NativeThemeCliArgs, RenderArgs, RenderFormat, SourceCliArgs,
};
#[cfg(feature = "rustdoc")]
use crate::cli::{RustdocArgs, RustdocCommand};
#[cfg(feature = "ascii")]
use crate::cli::{
    TextCharset, TextColorMode, TextDirection, TextGraphPresentation, TextGraphRoutingSpace,
    TextLayoutProfile, TextOutputCliArgs, TextWidthProfile,
};
use crate::error::CliError;
#[cfg(any(feature = "svg", feature = "ascii"))]
use crate::io::is_native_markdown_path;
use crate::resources::ResolvedResourcePolicy;
use merman::model::runtime::RuntimePolicy;
#[cfg(feature = "fixes")]
use std::collections::BTreeSet;
#[cfg(any(feature = "svg", feature = "ascii"))]
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
#[cfg(any(feature = "svg", feature = "ascii"))]
use std::time::Duration;

#[derive(Debug, Clone)]
pub(crate) struct InvocationFacts {
    pub(crate) cwd: Option<PathBuf>,
    pub(crate) stdin_is_terminal: bool,
    #[cfg(any(feature = "svg", feature = "ascii"))]
    pub(crate) stdout_is_terminal: bool,
    #[cfg(any(feature = "svg", feature = "ascii"))]
    pub(crate) color: ColorEnvironment,
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[derive(Debug, Clone, Default)]
pub(crate) struct ColorEnvironment {
    pub(crate) no_color: bool,
    #[cfg(feature = "ascii")]
    pub(crate) force_color: bool,
    #[cfg(feature = "ascii")]
    pub(crate) colorterm: Option<String>,
    #[cfg(feature = "ascii")]
    pub(crate) term: Option<String>,
}

// Feature-gated command variants are resolved once at the CLI boundary; boxing every large
// render variant would add an allocation to the hot dispatch path without changing ownership.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub(crate) enum ResolvedInvocation {
    Capabilities(CapabilitiesArgs),
    Detect(ResolvedDetect),
    Parse(ResolvedParse),
    #[cfg(feature = "svg")]
    Layout(ResolvedLayout),
    #[cfg(feature = "svg")]
    ThemeList {
        json: bool,
        color: bool,
    },
    #[cfg(feature = "svg")]
    ThemeExport {
        preset: merman::theme::BuiltinPreset,
        minimal: bool,
        output: ResolvedDestination,
    },
    #[cfg(feature = "svg")]
    ThemeCheck(ResolvedThemeCheck),
    #[cfg(feature = "analysis")]
    Lint(ResolvedLint),
    #[cfg(feature = "fixes")]
    Fix(ResolvedFix),
    #[cfg(feature = "analysis")]
    LintRules(LintRulesArgs),
    #[cfg(any(feature = "svg", feature = "ascii"))]
    Render(ResolvedSingleRender),
    #[cfg(feature = "markdown")]
    Batch(ResolvedBatchRender),
    #[cfg(feature = "svg")]
    Mmdc(ResolvedMmdcRender),
    #[cfg(feature = "rustdoc")]
    Rustdoc(ResolvedRustdoc),
    #[cfg(feature = "shell-completions")]
    Completion(CompletionArgs),
}

#[cfg(feature = "rustdoc")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RustdocAction {
    Build,
    Check,
}

#[cfg(feature = "rustdoc")]
#[derive(Debug)]
pub(crate) struct ResolvedRustdoc {
    pub(crate) action: RustdocAction,
    pub(crate) quiet: bool,
    pub(crate) operation_timeout: Option<Duration>,
    pub(crate) resources: ResolvedResourcePolicy,
    config: ResolvedRustdocConfig,
}

#[cfg(feature = "rustdoc")]
#[derive(Debug)]
enum ResolvedRustdocConfig {
    Requested(PathBuf),
    Prepared(crate::rustdoc::config::Config),
}

#[cfg(feature = "rustdoc")]
impl ResolvedRustdoc {
    pub(crate) fn requested_config(&self) -> Result<&Path, CliError> {
        match &self.config {
            ResolvedRustdocConfig::Requested(path) => Ok(path),
            ResolvedRustdocConfig::Prepared(_) => Err(CliError::Internal(
                "Rustdoc configuration was prepared more than once".to_string(),
            )),
        }
    }

    pub(crate) fn anchor_config(&mut self, cwd: &Path) {
        if let ResolvedRustdocConfig::Requested(path) = &mut self.config
            && !path.is_absolute()
        {
            *path = cwd.join(&*path);
        }
    }

    pub(crate) fn prepare_config(
        &mut self,
        config: crate::rustdoc::config::Config,
    ) -> Result<(), CliError> {
        if matches!(self.config, ResolvedRustdocConfig::Prepared(_)) {
            return Err(CliError::Internal(
                "Rustdoc configuration was prepared more than once".to_string(),
            ));
        }
        self.config = ResolvedRustdocConfig::Prepared(config);
        Ok(())
    }

    pub(crate) fn into_config(self) -> Result<crate::rustdoc::config::Config, CliError> {
        match self.config {
            ResolvedRustdocConfig::Prepared(config) => Ok(config),
            ResolvedRustdocConfig::Requested(_) => Err(CliError::Internal(
                "Rustdoc command reached dispatch without configuration preflight".to_string(),
            )),
        }
    }
}

#[derive(Debug)]
pub(crate) struct ResolvedDetect {
    pub(crate) input: ResolvedInput,
    pub(crate) resources: ResolvedResourcePolicy,
}

#[derive(Debug)]
pub(crate) struct ResolvedParse {
    pub(crate) input: ResolvedInput,
    pub(crate) pretty: bool,
    pub(crate) meta: bool,
    pub(crate) parse: ParseCliArgs,
    pub(crate) resources: ResolvedResourcePolicy,
}

#[cfg(feature = "svg")]
#[derive(Debug)]
pub(crate) struct ResolvedLayout {
    pub(crate) input: ResolvedInput,
    pub(crate) pretty: bool,
    pub(crate) snapshot: bool,
    pub(crate) operation_timeout: Option<Duration>,
    pub(crate) parse: ResolvedParseOptions,
    pub(crate) render: ResolvedRenderOptions,
    pub(crate) resources: ResolvedResourcePolicy,
}

#[cfg(feature = "svg")]
#[derive(Debug)]
pub(crate) struct ResolvedThemeCheck {
    pub(crate) input: ResolvedInput,
    pub(crate) operation_timeout: Option<Duration>,
    pub(crate) appearance: Option<merman::theme::Appearance>,
    pub(crate) strict_contrast: bool,
    pub(crate) json: bool,
}

#[cfg(feature = "analysis")]
#[derive(Debug)]
pub(crate) struct ResolvedLint {
    pub(crate) input: ResolvedInput,
    pub(crate) stdin_file_name: Option<PathBuf>,
    pub(crate) format: crate::cli::LintOutputFormat,
    pub(crate) pretty: bool,
    pub(crate) analysis: crate::cli::AnalysisCliArgs,
    pub(crate) resources: ResolvedResourcePolicy,
}

#[cfg(feature = "fixes")]
#[derive(Debug)]
pub(crate) struct ResolvedFix {
    pub(crate) input: ResolvedInput,
    pub(crate) stdin_file_name: Option<PathBuf>,
    pub(crate) mode: ResolvedFixMode,
    pub(crate) selectors: FixSelectors,
    pub(crate) quiet: bool,
    pub(crate) analysis: crate::cli::AnalysisCliArgs,
    pub(crate) resources: ResolvedResourcePolicy,
}

#[cfg(feature = "fixes")]
#[derive(Debug)]
pub(crate) enum ResolvedFixMode {
    Stdout,
    Check,
    Diff,
    Output(PathBuf),
    WriteInput(PathBuf),
}

#[cfg(feature = "fixes")]
#[derive(Debug)]
pub(crate) struct FixSelectors {
    pub(crate) rules: BTreeSet<String>,
    pub(crate) fixes: BTreeSet<crate::fix::FixId>,
}

#[cfg(all(feature = "svg", feature = "markdown"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResolvedWorkflow {
    Single,
    #[cfg(feature = "markdown")]
    MarkdownBatch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ResolvedInput {
    File(PathBuf),
    Stdin,
}

impl ResolvedInput {
    pub(crate) fn file(&self) -> Option<&Path> {
        match self {
            Self::File(path) => Some(path),
            Self::Stdin => None,
        }
    }
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ResolvedDestination {
    Stdout,
    File(PathBuf),
}

#[cfg(any(feature = "svg", feature = "ascii"))]
impl ResolvedDestination {
    pub(crate) fn file(&self) -> Option<&Path> {
        match self {
            Self::Stdout => None,
            Self::File(path) => Some(path),
        }
    }
}

#[cfg(any(feature = "svg", feature = "ascii"))]
// Text rendering carries the canonical ASCII policy and resource records by value; boxing this
// dispatch enum would add an allocation without changing the ownership boundary.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub(crate) enum ResolvedOutput {
    #[cfg(feature = "svg")]
    Svg {
        destination: ResolvedDestination,
        pipeline: Option<crate::cli::SvgPipelineKind>,
    },
    #[cfg(feature = "ascii")]
    Text {
        destination: ResolvedDestination,
        options: Box<merman::ascii::AsciiRenderOptions>,
        resources: merman::ascii::AsciiResourcePolicy,
        viewport: merman::ascii::AsciiViewportPolicy,
        report: bool,
    },
    #[cfg(feature = "png")]
    Png {
        destination: ResolvedDestination,
        raster: ResolvedRasterOptions,
        embedded_images: ResolvedEmbeddedImageOptions,
    },
    #[cfg(feature = "jpeg")]
    Jpeg {
        destination: ResolvedDestination,
        raster: ResolvedRasterOptions,
        embedded_images: ResolvedEmbeddedImageOptions,
    },
    #[cfg(feature = "pdf")]
    Pdf {
        destination: ResolvedDestination,
        options: ResolvedPdfOptions,
        embedded_images: ResolvedEmbeddedImageOptions,
        mmdc_fit_width_px: Option<f32>,
    },
}

#[cfg(any(feature = "svg", feature = "ascii"))]
impl ResolvedOutput {
    pub(crate) fn destination(&self) -> &ResolvedDestination {
        match self {
            #[cfg(feature = "svg")]
            Self::Svg { destination, .. } => destination,
            #[cfg(feature = "ascii")]
            Self::Text { destination, .. } => destination,
            #[cfg(feature = "png")]
            Self::Png { destination, .. } => destination,
            #[cfg(feature = "jpeg")]
            Self::Jpeg { destination, .. } => destination,
            #[cfg(feature = "pdf")]
            Self::Pdf { destination, .. } => destination,
        }
    }

    #[cfg(feature = "markdown")]
    pub(crate) fn format(&self) -> RenderFormat {
        match self {
            #[cfg(feature = "svg")]
            Self::Svg { .. } => RenderFormat::Svg,
            #[cfg(feature = "ascii")]
            Self::Text { .. } => {
                unreachable!("batch normalization rejects ASCII and Unicode output")
            }
            #[cfg(feature = "png")]
            Self::Png { .. } => RenderFormat::Png,
            #[cfg(feature = "jpeg")]
            Self::Jpeg { .. } => RenderFormat::Jpeg,
            #[cfg(feature = "pdf")]
            Self::Pdf { .. } => RenderFormat::Pdf,
        }
    }
}

#[cfg(any(feature = "png", feature = "jpeg"))]
#[derive(Debug, Clone, Copy)]
pub(crate) struct ResolvedRasterOptions {
    pub(crate) scale: f32,
    pub(crate) fit_width: Option<u32>,
    pub(crate) fit_height: Option<u32>,
    pub(crate) max_width: Option<u32>,
    pub(crate) max_height: Option<u32>,
    pub(crate) max_pixels: Option<u64>,
    pub(crate) unbounded: bool,
}

#[cfg(any(feature = "png", feature = "jpeg"))]
impl Default for ResolvedRasterOptions {
    fn default() -> Self {
        Self {
            scale: 1.0,
            fit_width: None,
            fit_height: None,
            max_width: None,
            max_height: None,
            max_pixels: None,
            unbounded: false,
        }
    }
}

#[cfg(feature = "pdf")]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ResolvedPdfOptions {
    pub(crate) filter_scale: Option<f32>,
    pub(crate) max_filter_image_pixels: Option<u64>,
    pub(crate) filter_images_unbounded: bool,
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ResolvedEmbeddedImageOptions {
    pub(crate) max_bytes_per_image: Option<u64>,
    pub(crate) max_total_bytes: Option<u64>,
    pub(crate) max_pixels_per_image: Option<u64>,
    pub(crate) max_total_pixels: Option<u64>,
    pub(crate) unbounded: bool,
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[derive(Debug)]
pub(crate) struct ResolvedRenderCommon {
    pub(crate) cwd: PathBuf,
    pub(crate) operation_timeout: Option<Duration>,
    pub(crate) parse: ResolvedParseOptions,
    pub(crate) theme: NativeThemeCliArgs,
    #[cfg(feature = "svg")]
    pub(crate) render: ResolvedRenderOptions,
    pub(crate) resources: ResolvedResourcePolicy,
    #[cfg(feature = "svg")]
    pub(crate) mmdc_background: Option<String>,
    #[cfg(feature = "svg")]
    pub(crate) css_file: Option<PathBuf>,
    #[cfg(feature = "svg")]
    pub(crate) quiet: bool,
    #[cfg(feature = "icons")]
    pub(crate) icons: ResolvedIconSources,
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[derive(Debug, Clone)]
pub(crate) struct ResolvedParseOptions {
    pub(crate) suppress_errors: bool,
    pub(crate) config_file: Option<PathBuf>,
    pub(crate) theme: Option<String>,
    pub(crate) theme_precedence: Option<merman::theme::ThemePrecedence>,
    pub(crate) runtime: ResolvedRuntimeOptions,
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[derive(Debug, Clone)]
pub(crate) struct ResolvedRuntimeOptions {
    pub(crate) runtime_policy: RuntimePolicy,
}

#[cfg(feature = "svg")]
#[derive(Debug, Clone, Default)]
pub(crate) struct ResolvedRenderOptions {
    #[cfg(feature = "layout-shoal")]
    pub(crate) preview_frame_in: Option<PathBuf>,
    #[cfg(feature = "layout-shoal")]
    pub(crate) preview_frame_out: Option<PathBuf>,
    #[cfg(feature = "native-fonts")]
    pub(crate) fonts: crate::cli::FontCliArgs,
    #[cfg(feature = "native-fonts")]
    pub(crate) font_context: ResolvedFontContext,
    pub(crate) math_renderer: Option<crate::cli::MathRendererKind>,
    pub(crate) adaptation: merman::svg::LayoutAdaptation,
    pub(crate) container_width: Option<f64>,
    pub(crate) container_height: Option<f64>,
    pub(crate) svg_id: Option<String>,
    pub(crate) hand_drawn_seed: Option<u64>,
}

#[cfg(feature = "native-fonts")]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) enum ResolvedFontContext {
    #[default]
    None,
    Mermaid {
        use_system: bool,
    },
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    RawSvg {
        use_system: bool,
    },
}

#[cfg(feature = "icons")]
#[derive(Debug, Clone, Default)]
pub(crate) struct ResolvedIconSources {
    pub(crate) packages: Vec<String>,
    pub(crate) named_sources: Vec<String>,
    #[cfg(feature = "network-icons")]
    pub(crate) allow_network: bool,
    #[cfg(feature = "network-icons")]
    pub(crate) allow_private_network: bool,
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[derive(Debug)]
pub(crate) struct ResolvedSingleRender {
    pub(crate) input: ResolvedInput,
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    pub(crate) input_kind: RenderInputKind,
    pub(crate) output: ResolvedOutput,
    pub(crate) common: ResolvedRenderCommon,
}

#[cfg(feature = "markdown")]
#[derive(Debug)]
pub(crate) struct ResolvedBatchRender {
    pub(crate) input: ResolvedInput,
    pub(crate) output_root: PathBuf,
    pub(crate) output: ResolvedOutput,
    pub(crate) common: ResolvedRenderCommon,
    #[cfg(feature = "parallel-markdown")]
    pub(crate) jobs: usize,
}

#[cfg(feature = "svg")]
#[derive(Debug)]
pub(crate) struct ResolvedMmdcRender {
    #[cfg(feature = "markdown")]
    pub(crate) workflow: ResolvedWorkflow,
    pub(crate) input: ResolvedInput,
    pub(crate) output: ResolvedOutput,
    pub(crate) common: ResolvedRenderCommon,
    pub(crate) compatibility: MmdcCompatibilityInputs,
    pub(crate) warn_on_implicit_stdin: bool,
    pub(crate) warn_on_implicit_output_format: bool,
    #[cfg(feature = "parallel-markdown")]
    pub(crate) jobs: usize,
}

#[cfg(feature = "svg")]
#[derive(Debug)]
pub(crate) struct MmdcCompatibilityInputs {
    pub(crate) puppeteer_config_file: Option<PathBuf>,
    #[cfg(feature = "markdown")]
    pub(crate) artefacts: Option<PathBuf>,
}

pub(crate) fn resolve(cli: Cli, facts: &InvocationFacts) -> Result<ResolvedInvocation, CliError> {
    match cli.command {
        RawCommand::Capabilities(args) => Ok(ResolvedInvocation::Capabilities(args)),
        RawCommand::Detect(args) => normalize_detect(args, facts).map(ResolvedInvocation::Detect),
        RawCommand::Parse(args) => normalize_parse(args, facts).map(ResolvedInvocation::Parse),
        #[cfg(feature = "svg")]
        RawCommand::Layout(args) => normalize_layout(args, facts).map(ResolvedInvocation::Layout),
        #[cfg(feature = "svg")]
        RawCommand::Theme(args) => match args.command {
            ThemeCommand::List { json } => Ok(ResolvedInvocation::ThemeList {
                json,
                color: facts.stdout_is_terminal && !facts.color.no_color,
            }),
            ThemeCommand::Export(args) => Ok(ResolvedInvocation::ThemeExport {
                preset: args.preset,
                minimal: args.minimal,
                output: match args.output {
                    Some(path) if path != Path::new("-") => ResolvedDestination::File(path),
                    _ => ResolvedDestination::Stdout,
                },
            }),
            ThemeCommand::Check(args) => Ok(ResolvedInvocation::ThemeCheck(ResolvedThemeCheck {
                input: resolve_native_input(args.input, facts.stdin_is_terminal, "theme check")?,
                operation_timeout: args.operation.timeout_ms.map(Duration::from_millis),
                appearance: args.appearance,
                strict_contrast: args.strict_contrast,
                json: args.json,
            })),
        },
        #[cfg(feature = "analysis")]
        RawCommand::Lint(args) => normalize_lint(args, facts).map(ResolvedInvocation::Lint),
        #[cfg(feature = "fixes")]
        RawCommand::Fix(args) => normalize_fix(args, facts).map(ResolvedInvocation::Fix),
        #[cfg(feature = "analysis")]
        RawCommand::LintRules(args) => {
            validate_analysis_output(args.format, args.pretty)?;
            Ok(ResolvedInvocation::LintRules(args))
        }
        #[cfg(any(feature = "svg", feature = "ascii"))]
        RawCommand::Render(args) => normalize_render(args, facts).map(ResolvedInvocation::Render),
        #[cfg(feature = "markdown")]
        RawCommand::Batch(args) => normalize_batch(args, facts).map(ResolvedInvocation::Batch),
        #[cfg(feature = "svg")]
        RawCommand::Mmdc(args) => normalize_mmdc(args, facts).map(ResolvedInvocation::Mmdc),
        #[cfg(feature = "rustdoc")]
        RawCommand::Rustdoc(args) => normalize_rustdoc(args).map(ResolvedInvocation::Rustdoc),
        #[cfg(feature = "shell-completions")]
        RawCommand::Completion(args) => Ok(ResolvedInvocation::Completion(args)),
    }
}

#[cfg(feature = "rustdoc")]
fn normalize_rustdoc(args: RustdocArgs) -> Result<ResolvedRustdoc, CliError> {
    let (action, args) = match args.command {
        RustdocCommand::Build(args) => (RustdocAction::Build, args),
        RustdocCommand::Check(args) => (RustdocAction::Check, args),
    };
    Ok(ResolvedRustdoc {
        action,
        quiet: args.quiet,
        operation_timeout: args.operation.timeout_ms.map(Duration::from_millis),
        resources: resolve_resource_policy(ResourceCliArgs::default())?,
        config: ResolvedRustdocConfig::Requested(args.config),
    })
}

fn validate_parse_args(args: &ParseCliArgs) -> Result<(), CliError> {
    validate_runtime_args(&args.source.runtime)
}

fn normalize_detect(args: DetectArgs, facts: &InvocationFacts) -> Result<ResolvedDetect, CliError> {
    Ok(ResolvedDetect {
        input: resolve_native_input(args.input, facts.stdin_is_terminal, "detect")?,
        resources: resolve_resource_policy(args.resources.into())?,
    })
}

fn normalize_parse(args: ParseArgs, facts: &InvocationFacts) -> Result<ResolvedParse, CliError> {
    validate_parse_args(&args.parse)?;
    Ok(ResolvedParse {
        input: resolve_native_input(args.input, facts.stdin_is_terminal, "parse")?,
        pretty: args.pretty,
        meta: args.meta,
        parse: args.parse,
        resources: resolve_resource_policy(args.resources)?,
    })
}

#[cfg(feature = "svg")]
fn normalize_layout(args: LayoutArgs, facts: &InvocationFacts) -> Result<ResolvedLayout, CliError> {
    let runtime_policy = resolve_render_runtime_policy(&args.parse.source, false)?;
    let mut parse = resolve_parse_options(args.parse.source, args.parse.theme, runtime_policy);
    if parse.theme.is_some() {
        parse.theme_precedence = Some(merman::theme::ThemePrecedence::Source);
    }
    Ok(ResolvedLayout {
        input: resolve_native_input(args.input, facts.stdin_is_terminal, "layout")?,
        pretty: args.pretty,
        snapshot: args.snapshot,
        operation_timeout: args.operation.timeout_ms.map(Duration::from_millis),
        parse,
        render: resolve_render_options(
            args.render.into_render_args(),
            #[cfg(feature = "native-fonts")]
            ResolvedFontContext::None,
        ),
        resources: resolve_resource_policy(args.resources)?,
    })
}

#[cfg(feature = "analysis")]
fn normalize_lint(args: LintArgs, facts: &InvocationFacts) -> Result<ResolvedLint, CliError> {
    validate_analysis_args(&args.analysis)?;
    validate_analysis_output(args.format, args.pretty)?;
    let input = resolve_native_input_with_named_stdin(
        args.input,
        facts.stdin_is_terminal,
        "lint",
        args.stdin_file_name.is_some(),
    )?;
    validate_stdin_file_name(&input, args.stdin_file_name.as_deref())?;
    Ok(ResolvedLint {
        input,
        stdin_file_name: args.stdin_file_name,
        format: args.format,
        pretty: args.pretty,
        analysis: args.analysis,
        resources: resolve_resource_policy(args.resources)?,
    })
}

#[cfg(feature = "fixes")]
fn normalize_fix(args: FixArgs, facts: &InvocationFacts) -> Result<ResolvedFix, CliError> {
    let mut analysis = args.analysis;
    if analysis.lint_profile.is_none() {
        analysis.lint_profile = Some(merman_analysis::AnalysisRuleProfile::Recommended);
    }
    for rule_id in &args.rules {
        analysis
            .disable_rules
            .retain(|disabled| disabled != rule_id);
        if !analysis.enable_rules.contains(rule_id) {
            analysis.enable_rules.push(rule_id.clone());
        }
    }
    validate_analysis_args(&analysis)?;
    let input = resolve_native_input_with_named_stdin(
        args.input,
        facts.stdin_is_terminal,
        "fix",
        args.stdin_file_name.is_some(),
    )?;
    validate_stdin_file_name(&input, args.stdin_file_name.as_deref())?;
    let mode = if args.check {
        ResolvedFixMode::Check
    } else if args.diff {
        ResolvedFixMode::Diff
    } else if args.write {
        let Some(path) = input.file() else {
            return Err(CliError::InvalidInput(
                "--write requires a file input, not stdin".to_string(),
            ));
        };
        ResolvedFixMode::WriteInput(path.to_path_buf())
    } else if let Some(path) = args.output {
        if path == Path::new("-") {
            return Err(CliError::InvalidInput(
                "`--output -` is ambiguous; omit `--output` to write fixed source to stdout"
                    .to_string(),
            ));
        }
        ResolvedFixMode::Output(path)
    } else {
        ResolvedFixMode::Stdout
    };
    Ok(ResolvedFix {
        input,
        stdin_file_name: args.stdin_file_name,
        mode,
        selectors: FixSelectors {
            rules: args.rules.into_iter().collect(),
            fixes: args.fixes.into_iter().collect(),
        },
        quiet: args.quiet,
        analysis,
        resources: resolve_resource_policy(args.resources)?,
    })
}

#[cfg(feature = "analysis")]
fn validate_analysis_output(
    format: crate::cli::LintOutputFormat,
    pretty: bool,
) -> Result<(), CliError> {
    if pretty && matches!(format, crate::cli::LintOutputFormat::Text) {
        return Err(CliError::InvalidInput(
            "--pretty requires JSON output; use `--format json --pretty`".to_string(),
        ));
    }
    Ok(())
}

#[cfg(feature = "analysis")]
fn validate_stdin_file_name(
    input: &ResolvedInput,
    stdin_file_name: Option<&Path>,
) -> Result<(), CliError> {
    if stdin_file_name.is_some() && !matches!(input, ResolvedInput::Stdin) {
        return Err(CliError::InvalidInput(
            "--stdin-file-name is only valid when reading from stdin".to_string(),
        ));
    }
    Ok(())
}

fn resolve_runtime_policy(args: &RuntimeCliArgs) -> Result<RuntimePolicy, CliError> {
    #[cfg(all(
        feature = "system-clock",
        feature = "system-timezone",
        feature = "system-random"
    ))]
    if args.policy == RuntimePolicyKind::Native
        && (args.system_clock || args.system_timezone || args.system_random)
    {
        return Err(CliError::InvalidInput(
            "--runtime native cannot be combined with individual system adapter flags".to_string(),
        ));
    }

    #[cfg(feature = "system-timezone")]
    if args.system_timezone && args.fixed_local_offset_minutes.is_some() {
        return Err(CliError::InvalidInput(
            "--system-timezone cannot be combined with --fixed-local-offset-minutes".to_string(),
        ));
    }
    crate::config::resolve_runtime_policy(args)
}

fn validate_runtime_args(args: &RuntimeCliArgs) -> Result<(), CliError> {
    resolve_runtime_policy(args).map(|_| ())
}

#[cfg(any(feature = "svg", feature = "ascii"))]
fn resolve_render_runtime_policy(
    parse: &SourceCliArgs,
    quiet: bool,
) -> Result<RuntimePolicy, CliError> {
    #[cfg(feature = "system-timing")]
    if quiet && parse.runtime.system_timing {
        let mut runtime = parse.runtime.clone();
        runtime.system_timing = false;
        return resolve_runtime_policy(&runtime);
    }
    let _ = quiet;
    resolve_runtime_policy(&parse.runtime)
}

fn resolve_resource_policy(args: ResourceCliArgs) -> Result<ResolvedResourcePolicy, CliError> {
    let mut policy = ResolvedResourcePolicy::for_profile(args.profile);
    let mut applied = std::collections::HashSet::new();

    for resource_override in args.limits {
        apply_resource_override(
            &mut policy,
            &mut applied,
            &resource_override.stable_id,
            resource_override.value,
        )?;
    }

    Ok(policy)
}

fn apply_resource_override(
    policy: &mut ResolvedResourcePolicy,
    applied: &mut std::collections::HashSet<String>,
    stable_id: &str,
    value: u64,
) -> Result<(), CliError> {
    if !applied.insert(stable_id.to_string()) {
        return Err(CliError::InvalidInput(format!(
            "resource limit `{stable_id}` was specified more than once"
        )));
    }
    policy
        .apply_override(stable_id, value)
        .map_err(|error| CliError::InvalidInput(error.to_string()))
}

#[cfg(feature = "analysis")]
fn validate_analysis_args(args: &crate::cli::AnalysisCliArgs) -> Result<(), CliError> {
    validate_runtime_args(&args.runtime)?;
    for rule in &args.enable_rules {
        if args.disable_rules.contains(rule) {
            return Err(CliError::InvalidInput(format!(
                "lint rule `{rule}` cannot be both enabled and disabled"
            )));
        }
    }
    Ok(())
}

#[cfg(any(feature = "svg", feature = "ascii"))]
fn normalize_render(
    args: RenderArgs,
    facts: &InvocationFacts,
) -> Result<ResolvedSingleRender, CliError> {
    let runtime_policy =
        resolve_render_runtime_policy(&args.options.graphical.parse, args.options.graphical.quiet)?;
    let resources = resolve_resource_policy(args.resources.clone())?;
    let input = resolve_native_input(args.input, facts.stdin_is_terminal, "render")?;
    validate_theme_stdin(&input, &args.options.graphical.theme)?;
    if input.file().is_some_and(is_native_markdown_path) {
        let message = if cfg!(feature = "markdown") {
            "render accepts one Mermaid diagram. Use `merman-cli batch` for Markdown input."
        } else {
            "render accepts one Mermaid diagram. For Markdown input, pipe the contents of one Mermaid code block to `merman-cli render -`."
        };
        return Err(CliError::InvalidInput(message.to_owned()));
    }
    let format = infer_native_format(args.output.as_deref(), args.options.format)?;
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    let input_kind = resolve_input_kind(args.input_kind, &input);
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
    if args.fit_width && input_kind == RenderInputKind::Svg {
        return Err(CliError::InvalidInput(
            "--fit-width requires Mermaid input".to_owned(),
        ));
    }
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    if input_kind == RenderInputKind::Svg && !format.requires_svg_encoding() {
        return Err(CliError::InvalidInput(
            "SVG input requires a compiled PNG, JPEG, or PDF output format".to_string(),
        ));
    }
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    if input_kind == RenderInputKind::Svg {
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
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    validate_binary_stdout(format, &destination, facts)?;
    let output = resolved_native_output(format, destination, &args.options, facts)?;
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    let raw_svg = input_kind == RenderInputKind::Svg;
    #[cfg(feature = "native-fonts")]
    let font_context = resolve_render_font_context(
        &args.options.graphical.render.fonts,
        format,
        args.options.graphical.css_file.as_deref(),
        #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
        raw_svg,
    )?;
    let common = resolve_native_common(
        args.options.graphical,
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
fn normalize_batch(
    args: BatchArgs,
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
    validate_graphical_output_options(render_format, &args.options.graphical)?;
    let output_path = output_dir.join(&source_file_name);
    let output = resolved_graphical_output(
        render_format,
        ResolvedDestination::File(output_path),
        &args.options.graphical,
    )?;
    #[cfg(feature = "parallel-markdown")]
    let jobs = resolve_parallel_jobs(args.jobs, &resources)?;
    #[cfg(feature = "native-fonts")]
    let font_context = resolve_mermaid_font_context(
        &args.options.graphical.render.fonts,
        render_format,
        args.options.graphical.css_file.as_deref(),
    )?;
    let common = resolve_native_common(
        args.options.graphical,
        args.operation,
        runtime_policy,
        resources,
        working_directory(facts)?,
        #[cfg(feature = "native-fonts")]
        font_context,
    )?;

    Ok(ResolvedBatchRender {
        input,
        output_root: output_dir,
        output,
        common,
        #[cfg(feature = "parallel-markdown")]
        jobs,
    })
}

#[cfg(feature = "svg")]
fn normalize_mmdc(args: MmdcArgs, facts: &InvocationFacts) -> Result<ResolvedMmdcRender, CliError> {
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
    let render = RenderCliArgs {
        #[cfg(feature = "native-fonts")]
        fonts: args.render.fonts.clone(),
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
    #[cfg(feature = "markdown")]
    if matches!(workflow, ResolvedWorkflow::MarkdownBatch)
        && matches!(destination, ResolvedDestination::Stdout)
    {
        return Err(CliError::InvalidInput(
            "mmdc cannot write Markdown output to stdout".to_string(),
        ));
    }
    validate_mmdc_output_options(format, &args)?;
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    validate_binary_stdout(format, &destination, facts)?;
    let output_is_stdout = matches!(destination, ResolvedDestination::Stdout);
    let output = resolved_mmdc_output(format, destination, &args)?;
    #[cfg(feature = "native-fonts")]
    let font_context =
        resolve_mermaid_font_context(&render.fonts, format, args.css_file.as_deref())?;
    #[cfg(feature = "parallel-markdown")]
    let jobs = if markdown_input {
        resolve_parallel_jobs(args.jobs, &resources)?
    } else {
        1
    };
    let common = ResolvedRenderCommon {
        cwd: working_directory(facts)?.to_path_buf(),
        operation_timeout: args.operation.timeout_ms.map(Duration::from_millis),
        parse: resolve_parse_options(parse, Some(theme.as_str().to_owned()), runtime_policy),
        theme: NativeThemeCliArgs::default(),
        render: resolve_render_options(
            render,
            #[cfg(feature = "native-fonts")]
            font_context,
        ),
        resources,
        mmdc_background: Some(
            args.background_color
                .clone()
                .unwrap_or_else(|| "white".to_string()),
        ),
        css_file: args.css_file.clone(),
        quiet: args.quiet || output_is_stdout,
        #[cfg(feature = "icons")]
        icons: ResolvedIconSources {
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

fn resolve_native_input(
    input: Option<PathBuf>,
    stdin_is_terminal: bool,
    command: &'static str,
) -> Result<ResolvedInput, CliError> {
    match input {
        Some(path) if path == Path::new("-") => Ok(ResolvedInput::Stdin),
        Some(path) => Ok(ResolvedInput::File(path)),
        None if stdin_is_terminal => Err(CliError::MissingInput { command }),
        None => Ok(ResolvedInput::Stdin),
    }
}

#[cfg(any(feature = "svg", feature = "ascii"))]
fn working_directory(facts: &InvocationFacts) -> Result<&Path, CliError> {
    facts.cwd.as_deref().ok_or_else(|| {
        CliError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "current working directory is unavailable",
        ))
    })
}

#[cfg(feature = "analysis")]
fn resolve_native_input_with_named_stdin(
    input: Option<PathBuf>,
    stdin_is_terminal: bool,
    command: &'static str,
    stdin_was_selected_by_option: bool,
) -> Result<ResolvedInput, CliError> {
    if input.is_none() && stdin_was_selected_by_option {
        return Ok(ResolvedInput::Stdin);
    }
    resolve_native_input(input, stdin_is_terminal, command)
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
            #[cfg(feature = "svg")]
            {
                return RenderInputKind::Svg;
            }
        }
        RenderInputKind::Mermaid
    })
}

#[cfg(any(feature = "svg", feature = "ascii"))]
fn infer_native_format(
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
        .and_then(crate::cli::render_format_spec);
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
                "cannot infer a compiled output format from {}: `{}` output is unavailable because this binary was built without the `{}` feature",
                crate::error::safe_path(path),
                inferred.canonical,
                inferred.feature
            ))
        }),
        (None, None) if extension.is_some() => Err(CliError::InvalidInput(format!(
            "cannot infer a compiled output format from {}",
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
    match extension {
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

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
fn validate_binary_stdout(
    format: RenderFormat,
    destination: &ResolvedDestination,
    facts: &InvocationFacts,
) -> Result<(), CliError> {
    if facts.stdout_is_terminal
        && matches!(destination, ResolvedDestination::Stdout)
        && format.requires_svg_encoding()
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
            Ok(ResolvedOutput::Text {
                destination,
                options: Box::new(render_options),
                resources,
                viewport,
                report: text.ascii_report,
            })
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
    let output = match format {
        RenderFormat::Svg => ResolvedOutput::Svg {
            destination,
            pipeline: options.svg_pipeline,
        },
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
            raster: resolve_raster_options(&options.raster)?,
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
fn resolve_text_output_options(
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
fn resolve_text_viewport_options(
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
fn resolve_auto_text_color(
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
    let output = match format {
        RenderFormat::Svg => ResolvedOutput::Svg {
            destination,
            pipeline: args.svg_pipeline,
        },
        #[cfg(feature = "ascii")]
        RenderFormat::Ascii | RenderFormat::Unicode => unreachable!("mmdc has no text output"),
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

#[cfg(any(feature = "svg", feature = "ascii"))]
fn resolve_native_common(
    options: crate::cli::GraphicalRenderCliArgs,
    operation: crate::cli::OperationCliArgs,
    runtime_policy: RuntimePolicy,
    resources: ResolvedResourcePolicy,
    cwd: &Path,
    #[cfg(feature = "native-fonts")] font_context: ResolvedFontContext,
) -> Result<ResolvedRenderCommon, CliError> {
    let crate::cli::GraphicalRenderCliArgs {
        #[cfg(feature = "svg")]
        css_file,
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
        cwd: cwd.to_path_buf(),
        operation_timeout: operation.timeout_ms.map(Duration::from_millis),
        parse,
        theme,
        #[cfg(feature = "svg")]
        render: resolve_render_options(
            render,
            #[cfg(feature = "native-fonts")]
            font_context,
        ),
        resources,
        #[cfg(feature = "svg")]
        mmdc_background: None,
        #[cfg(feature = "svg")]
        css_file,
        #[cfg(feature = "svg")]
        quiet,
        #[cfg(feature = "icons")]
        icons: ResolvedIconSources {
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
fn resolve_parse_options(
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
fn resolve_render_options(
    args: RenderCliArgs,
    #[cfg(feature = "native-fonts")] font_context: ResolvedFontContext,
) -> ResolvedRenderOptions {
    ResolvedRenderOptions {
        #[cfg(feature = "layout-shoal")]
        preview_frame_in: None,
        #[cfg(feature = "layout-shoal")]
        preview_frame_out: None,
        #[cfg(feature = "native-fonts")]
        fonts: args.fonts,
        #[cfg(feature = "native-fonts")]
        font_context,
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
    resolve_mermaid_font_context(args, format, css_file)
}

#[cfg(feature = "native-fonts")]
pub(crate) fn resolve_mermaid_font_context(
    args: &crate::cli::FontCliArgs,
    format: RenderFormat,
    css_file: Option<&Path>,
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

    let svg_output = format == RenderFormat::Svg;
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
    } else {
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
        if explicit || use_system {
            if css_file.is_some() {
                return Err(CliError::InvalidInput(
                    "native text measurement does not support --css-file (post-layout styling); configure typography through Mermaid configuration, or use --font-measurement deterministic without font sources".to_string(),
                ));
            }
            return Ok(ResolvedFontContext::Mermaid { use_system });
        }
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
    }
    if args.max_bytes.is_some() && !svg_output {
        return Err(CliError::InvalidInput(
            "--font-max-bytes requires a native font context for encoded output. Use --font-system on or --font-file PATH and omit --font-measurement deterministic.".to_owned(),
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

#[cfg(any(feature = "svg", feature = "ascii"))]
fn validate_native_output_options(
    format: RenderFormat,
    options: &NativeRenderOptions,
) -> Result<(), CliError> {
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
    #[cfg(not(feature = "svg"))]
    let _ = options;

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
            return Err(CliError::InvalidInput(format!(
                "--pdf-filter-scale and other PDF options are not valid with --format {}",
                format.extension()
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
        if options.render.math_renderer.is_some()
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
fn validate_theme_stdin(input: &ResolvedInput, theme: &NativeThemeCliArgs) -> Result<(), CliError> {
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
fn runtime_options_are_configured(options: &RuntimeCliArgs) -> bool {
    options.policy != RuntimePolicyKind::Deterministic
        || {
            #[cfg(feature = "system-clock")]
            {
                options.system_clock
            }
            #[cfg(not(feature = "system-clock"))]
            {
                false
            }
        }
        || {
            #[cfg(feature = "system-timezone")]
            {
                options.system_timezone
            }
            #[cfg(not(feature = "system-timezone"))]
            {
                false
            }
        }
        || {
            #[cfg(feature = "system-random")]
            {
                options.system_random
            }
            #[cfg(not(feature = "system-random"))]
            {
                false
            }
        }
        || {
            #[cfg(feature = "system-timing")]
            {
                options.system_timing
            }
            #[cfg(not(feature = "system-timing"))]
            {
                false
            }
        }
        || options.fixed_today.is_some()
        || options.fixed_unix_millis.is_some()
        || options.fixed_local_offset_minutes.is_some()
}

#[cfg(feature = "svg")]
fn is_strict_markdown_path(path: &Path) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| matches!(extension, "md" | "markdown"))
}

#[cfg(feature = "svg")]
fn validate_mmdc_output_path(path: &Path) -> Result<(), CliError> {
    if path == Path::new("-") {
        return Ok(());
    }
    let Some(extension) = path.extension().and_then(OsStr::to_str) else {
        return Err(invalid_mmdc_output_extension(path));
    };
    if matches!(extension, "md" | "markdown" | "svg") {
        return Ok(());
    }
    #[cfg(feature = "png")]
    if extension == "png" {
        return Ok(());
    }
    #[cfg(feature = "pdf")]
    if extension == "pdf" {
        return Ok(());
    }
    Err(invalid_mmdc_output_extension(path))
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
        Some(path) => PathBuf::from(format!("{}.{}", path.to_string_lossy(), format.extension())),
        None => PathBuf::from(format!("out.{}", format.extension())),
    }
}

#[cfg(feature = "parallel-markdown")]
fn resolve_parallel_jobs(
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

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn facts(stdin_is_terminal: bool) -> InvocationFacts {
        InvocationFacts {
            cwd: Some(PathBuf::from(".")),
            stdin_is_terminal,
            #[cfg(any(feature = "svg", feature = "ascii"))]
            stdout_is_terminal: false,
            #[cfg(any(feature = "svg", feature = "ascii"))]
            color: ColorEnvironment::default(),
        }
    }

    #[cfg(feature = "svg")]
    #[test]
    fn theme_check_infers_stdin_only_for_a_pipe() {
        let implicit = || Cli::try_parse_from(["merman-cli", "theme", "check"]).unwrap();
        assert!(matches!(
            resolve(implicit(), &facts(true)),
            Err(CliError::MissingInput {
                command: "theme check"
            })
        ));
        let explicit = Cli::try_parse_from(["merman-cli", "theme", "check", "-"]).unwrap();
        for (cli, input_facts) in [(implicit(), facts(false)), (explicit, facts(true))] {
            assert!(matches!(
                resolve(cli, &input_facts),
                Ok(ResolvedInvocation::ThemeCheck(ResolvedThemeCheck {
                    input: ResolvedInput::Stdin,
                    ..
                }))
            ));
        }
    }

    #[cfg(all(any(unix, windows), any(feature = "svg", feature = "ascii")))]
    fn non_unicode_path(prefix: &str) -> PathBuf {
        #[cfg(unix)]
        let name = {
            use std::os::unix::ffi::OsStringExt;
            let mut bytes = prefix.as_bytes().to_vec();
            bytes.push(0xff);
            std::ffi::OsString::from_vec(bytes)
        };
        #[cfg(windows)]
        let name = {
            use std::os::windows::ffi::OsStringExt;
            let units: Vec<_> = prefix.encode_utf16().chain([0xd800]).collect();
            std::ffi::OsString::from_wide(&units)
        };
        PathBuf::from(name)
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    #[test]
    fn native_appearance_requires_a_native_theme() {
        for (command, input) in [
            ("render", "missing.mmd"),
            #[cfg(feature = "markdown")]
            ("batch", "missing.md"),
        ] {
            let resolve_options = |options: &[&str]| {
                let cli = Cli::try_parse_from(
                    ["merman-cli", command, input]
                        .into_iter()
                        .chain(options.iter().copied()),
                )
                .expect("parse native theme options");
                resolve(cli, &facts(true))
            };
            for options in [
                ["--appearance", "dark"].as_slice(),
                ["--theme", "default", "--appearance", "dark"].as_slice(),
            ] {
                let result = resolve_options(options);
                assert!(
                    matches!(&result, Err(CliError::InvalidInput(message)) if message.contains("--appearance requires --theme")),
                    "{command} {options:?}: {result:?}"
                );
            }
            for options in [
                [].as_slice(),
                ["--theme", "default"].as_slice(),
                ["--theme", "studio", "--appearance", "dark"].as_slice(),
                ["--theme", "theme.json", "--appearance", "dark"].as_slice(),
                ["--theme", "-", "--appearance", "dark"].as_slice(),
            ] {
                let result = resolve_options(options);
                assert!(result.is_ok(), "{command} {options:?}: {result:?}");
            }
        }
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    #[test]
    fn native_theme_paths_use_the_invocation_directory_and_remain_protected() {
        let directory = tempfile::tempdir().unwrap();
        let cwd = directory.path();
        std::fs::create_dir(cwd.join("themes")).unwrap();
        let names = [
            PathBuf::from(cwd.file_name().unwrap()),
            Path::new("themes").join("saved-theme"),
            // Apple filesystems validate UTF-8 names before the CLI can read them.
            #[cfg(any(all(unix, not(target_vendor = "apple")), windows))]
            non_unicode_path("saved-theme-"),
        ];
        let document = merman::theme::BuiltinPreset::Studio.json();
        let mut facts = facts(true);
        facts.cwd = Some(cwd.to_path_buf());
        let control = merman::OperationControl::new();

        for relative in names {
            let path = cwd.join(&relative);
            std::fs::write(&path, document).unwrap();
            let args = ["merman-cli", "render", "-", "--theme"].map(OsStr::new);
            let args = args.into_iter().chain([relative.as_os_str()]);
            let cli = Cli::try_parse_from(args.clone()).unwrap();
            let resolved = resolve(cli, &facts).unwrap();
            let (invocation, _) = crate::output::preflight(resolved, cwd, &control)
                .unwrap()
                .into_parts();
            let ResolvedInvocation::Render(render) = invocation else {
                panic!("expected the native render invocation");
            };
            assert!(matches!(
                &render.common.theme.theme,
                Some(crate::theme::ThemeInput::Document(ResolvedInput::File(file))) if file == &path
            ));
            assert!(
                crate::theme::prepare(&render.common.theme, &mut std::io::empty(), &control)
                    .unwrap()
                    .is_some()
            );

            let cli =
                Cli::try_parse_from(args.chain([OsStr::new("--output"), relative.as_os_str()]))
                    .unwrap();
            let resolved = resolve(cli, &facts).unwrap();
            assert!(matches!(
                crate::output::preflight(resolved, cwd, &control),
                Err(CliError::InvalidOutput(message)) if message.contains("theme document input")
            ));
            assert_eq!(std::fs::read(&path).unwrap(), document.as_bytes());
        }
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    #[test]
    fn native_theme_explicit_paths_report_auxiliary_file_errors() {
        use crate::error::InputRole;
        use crate::input::InputReadError;

        let directory = tempfile::tempdir().unwrap();
        let cwd = directory.path();
        std::fs::create_dir(cwd.join("themes")).unwrap();
        let cases = [
            (PathBuf::from("missing-theme.JSON"), false),
            (PathBuf::from("themes/missing-theme"), false),
            (PathBuf::from("./missing-theme"), false),
            (cwd.join("missing-theme"), false),
            #[cfg(any(unix, windows))]
            (non_unicode_path("missing-theme-"), false),
            (PathBuf::from("."), true),
            (PathBuf::from(".."), true),
            (PathBuf::from("themes/"), true),
        ];
        let mut facts = facts(true);
        facts.cwd = Some(cwd.to_path_buf());
        let control = merman::OperationControl::new();

        for (path, is_directory) in cases {
            let args = ["merman-cli", "render", "-", "--theme"].map(OsStr::new);
            let cli = Cli::try_parse_from(args.into_iter().chain([path.as_os_str()])).unwrap();
            let resolved = resolve(cli, &facts).unwrap();
            let Err(error) = crate::output::preflight(resolved, cwd, &control) else {
                panic!("preflight accepted {path:?}");
            };
            assert!(
                matches!(
                    (is_directory, &error),
                    (
                        true,
                        CliError::Input {
                            role: InputRole::Auxiliary,
                            error: InputReadError::NotRegularFile { .. },
                        }
                    ) | (
                        false,
                        CliError::Input {
                            role: InputRole::Auxiliary,
                            error: InputReadError::NotFound { .. },
                        }
                    ),
                ),
                "{path:?}: {error}"
            );
        }
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    #[test]
    fn native_theme_bare_name_lookup_follows_invocation_validation() {
        let directory = tempfile::tempdir().unwrap();
        let mut facts = facts(true);
        facts.cwd = Some(directory.path().to_path_buf());
        for &(extra, expected) in &[
            (&[][..], "expected a Theme v2 JSON file"),
            (
                &["--output", "unrecognized.extension"][..],
                "cannot infer a compiled output format",
            ),
            #[cfg(feature = "system-timezone")]
            (
                &["--system-timezone", "--fixed-local-offset-minutes", "60"][..],
                "--system-timezone cannot be combined with --fixed-local-offset-minutes",
            ),
        ] {
            let args = ["merman-cli", "render", "-", "--theme", "missing-theme"];
            let cli = Cli::try_parse_from(args.into_iter().chain(extra.iter().copied())).unwrap();
            assert!(
                matches!(
                    resolve(cli, &facts),
                    Err(CliError::InvalidInput(message)) if message.contains(expected)
                ),
                "{extra:?}"
            );
        }

        #[cfg(feature = "markdown")]
        {
            let cli = Cli::try_parse_from(["merman-cli", "batch", "-", "--theme", "missing-theme"])
                .unwrap();
            assert!(matches!(
                resolve(cli, &facts),
                Err(CliError::InvalidInput(message)) if message.contains("batch stdin requires --stdin-file-name and --output-dir")
            ));
        }
    }

    #[cfg(feature = "svg")]
    #[test]
    fn mmdc_accepts_kebab_case_config_and_svg_id() {
        let cli = Cli::try_parse_from([
            "merman-cli",
            "mmdc",
            "-i",
            "-",
            "--config-file",
            "diagram.json",
            "--svg-id",
            "diagram-id",
        ])
        .unwrap();
        let RawCommand::Mmdc(args) = cli.command else {
            panic!("expected mmdc arguments");
        };
        assert_eq!(
            args.parse.config_file.as_deref(),
            Some(Path::new("diagram.json"))
        );
        assert_eq!(args.render.svg_id.as_deref(), Some("diagram-id"));
    }

    #[cfg(feature = "rustdoc")]
    #[test]
    fn rustdoc_accepts_short_config_and_quiet_options() {
        let cli = Cli::try_parse_from(["merman-cli", "rustdoc", "check", "-q", "-c", "docs.toml"])
            .unwrap();
        let RawCommand::Rustdoc(RustdocArgs {
            command: RustdocCommand::Check(args),
        }) = cli.command
        else {
            panic!("expected rustdoc check arguments");
        };
        assert_eq!(args.config, Path::new("docs.toml"));
        assert!(args.quiet);
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    #[test]
    fn native_format_requires_explicit_selection_for_an_unknown_suffix() {
        let path = Some(Path::new("diagram.svg.tmp"));
        let format = RenderFormat::default();
        assert_eq!(infer_native_format(path, Some(format)).unwrap(), format);
        let error = infer_native_format(path, None).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("cannot infer a compiled output format")
        );
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    #[test]
    fn native_format_recognizes_known_suffixes_even_when_unavailable() {
        use clap::ValueEnum;

        let requested = RenderFormat::default();
        let requested_name = requested.to_possible_value().unwrap();
        for (suffix, format, feature, available) in [
            ("SvG", "svg", "svg", cfg!(feature = "svg")),
            ("PNG", "png", "png", cfg!(feature = "png")),
            ("jpg", "jpg", "jpeg", cfg!(feature = "jpeg")),
            ("JPEG", "jpg", "jpeg", cfg!(feature = "jpeg")),
            ("pdf", "pdf", "pdf", cfg!(feature = "pdf")),
            ("txt", "ascii", "ascii", cfg!(feature = "ascii")),
            ("ascii", "ascii", "ascii", cfg!(feature = "ascii")),
            ("unicode", "unicode", "ascii", cfg!(feature = "ascii")),
        ] {
            let path = PathBuf::from(format!("diagram.{suffix}"));
            let inference = infer_native_format(Some(&path), None);
            if available {
                assert_eq!(
                    inference.unwrap().to_possible_value().unwrap().get_name(),
                    format,
                    "{path:?}"
                );
            } else {
                let error = inference.unwrap_err().to_string();
                assert!(
                    error.contains(&format!("without the `{feature}` feature")),
                    "{error}"
                );
            }
            let explicit = infer_native_format(Some(&path), Some(requested));
            if requested_name.get_name() == format {
                assert_eq!(explicit.unwrap(), requested);
            } else {
                let error = explicit.unwrap_err().to_string();
                assert!(error.contains("conflicts with output path"), "{error}");
            }
        }
    }

    #[cfg(all(any(unix, windows), any(feature = "svg", feature = "ascii")))]
    #[test]
    fn native_format_distinguishes_non_unicode_suffixes_from_no_suffix() {
        let with_suffix = non_unicode_path("diagram.");
        assert!(
            with_suffix
                .extension()
                .is_some_and(|suffix| suffix.to_str().is_none())
        );
        assert!(matches!(
            infer_native_format(Some(&with_suffix), None),
            Err(CliError::InvalidInput(message)) if message.contains("cannot infer a compiled output format")
        ));
        let format = RenderFormat::default();
        assert_eq!(
            infer_native_format(Some(&with_suffix), Some(format)).unwrap(),
            format
        );
        let without_suffix = non_unicode_path("diagram-");
        assert_eq!(
            infer_native_format(Some(&without_suffix), None).unwrap(),
            format
        );
    }

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    #[test]
    fn binary_output_requires_a_file_or_redirected_stdout() {
        let cases: &[(&[&str], &str)] = &[
            #[cfg(feature = "png")]
            (&["render", "-", "--format", "png"], "png"),
            #[cfg(feature = "png")]
            (&["mmdc", "-i", "-", "--outputFormat", "png"], "png"),
            #[cfg(feature = "jpeg")]
            (&["render", "-", "--format", "jpg"], "jpg"),
            #[cfg(feature = "pdf")]
            (&["render", "-", "--format", "pdf"], "pdf"),
            #[cfg(feature = "pdf")]
            (&["mmdc", "-i", "-", "--outputFormat", "pdf"], "pdf"),
        ];
        let mut terminal = facts(false);
        terminal.stdout_is_terminal = true;
        for &(args, extension) in cases {
            let invocation = |path: &str| {
                Cli::try_parse_from(
                    ["merman-cli"]
                        .into_iter()
                        .chain(args.iter().copied())
                        .chain(["--output", path]),
                )
                .unwrap()
            };
            let error = resolve(invocation("-"), &terminal).unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains(&format!("binary {extension} output to a terminal"))
            );
            assert!(resolve(invocation("-"), &facts(false)).is_ok());
            assert!(resolve(invocation(&format!("diagram.{extension}")), &terminal).is_ok());
        }

        let svg = Cli::try_parse_from(["merman-cli", "render", "-", "--output", "-"]).unwrap();
        assert!(resolve(svg, &terminal).is_ok());
    }

    #[cfg(feature = "ascii")]
    #[test]
    fn native_text_formats_share_txt_and_identify_conflicting_extensions() {
        let txt = Some(Path::new("out.txt"));
        assert_eq!(infer_native_format(txt, None).unwrap(), RenderFormat::Ascii);
        assert_eq!(
            infer_native_format(txt, Some(RenderFormat::Unicode)).unwrap(),
            RenderFormat::Unicode
        );

        let error = infer_native_format(Some(Path::new("out.ASCII")), Some(RenderFormat::Unicode))
            .unwrap_err();
        let message = error.to_string();
        assert!(message.contains("--format unicode"), "{message}");
        assert!(message.contains("out.ASCII"), "{message}");
    }

    #[cfg(feature = "ascii")]
    fn color_facts(
        stdout_is_terminal: bool,
        no_color: bool,
        force_color: bool,
        colorterm: Option<&str>,
        term: Option<&str>,
    ) -> InvocationFacts {
        InvocationFacts {
            cwd: Some(PathBuf::from(".")),
            stdin_is_terminal: false,
            stdout_is_terminal,
            color: ColorEnvironment {
                no_color,
                force_color,
                colorterm: colorterm.map(str::to_owned),
                term: term.map(str::to_owned),
            },
        }
    }

    #[cfg(feature = "ascii")]
    #[test]
    fn auto_text_color_honors_no_color_before_force_color() {
        let facts = color_facts(true, true, true, Some("truecolor"), Some("xterm-256color"));

        assert_eq!(
            resolve_auto_text_color(&facts, &ResolvedDestination::Stdout),
            crate::cli::TextColorMode::Plain
        );
    }

    #[cfg(feature = "ascii")]
    #[test]
    fn auto_text_color_force_bypasses_destination_and_tty_checks() {
        let truecolor = color_facts(false, false, true, Some("24BIT"), Some("dumb"));
        assert_eq!(
            resolve_auto_text_color(
                &truecolor,
                &ResolvedDestination::File(PathBuf::from("diagram.txt"))
            ),
            crate::cli::TextColorMode::Truecolor
        );

        let fallback = color_facts(false, false, true, None, Some("dumb"));
        assert_eq!(
            resolve_auto_text_color(&fallback, &ResolvedDestination::Stdout),
            crate::cli::TextColorMode::Ansi256
        );
    }

    #[cfg(feature = "ascii")]
    #[test]
    fn auto_text_color_requires_terminal_stdout_without_force() {
        let capable = color_facts(
            true,
            false,
            false,
            Some("truecolor"),
            Some("xterm-256color"),
        );

        assert_eq!(
            resolve_auto_text_color(
                &capable,
                &ResolvedDestination::File(PathBuf::from("diagram.txt"))
            ),
            crate::cli::TextColorMode::Plain
        );

        let piped = color_facts(
            false,
            false,
            false,
            Some("truecolor"),
            Some("xterm-256color"),
        );
        assert_eq!(
            resolve_auto_text_color(&piped, &ResolvedDestination::Stdout),
            crate::cli::TextColorMode::Plain
        );
    }

    #[cfg(feature = "ascii")]
    #[test]
    fn auto_text_color_distinguishes_terminal_capabilities() {
        for (colorterm, term, expected) in [
            (
                Some("TRUECOLOR"),
                Some("screen"),
                crate::cli::TextColorMode::Truecolor,
            ),
            (
                None,
                Some("xterm-256color"),
                crate::cli::TextColorMode::Ansi256,
            ),
            (None, Some("xterm"), crate::cli::TextColorMode::Ansi16),
            (None, Some("dumb"), crate::cli::TextColorMode::Plain),
            (None, None, crate::cli::TextColorMode::Plain),
        ] {
            let facts = color_facts(true, false, false, colorterm, term);
            assert_eq!(
                resolve_auto_text_color(&facts, &ResolvedDestination::Stdout),
                expected,
                "unexpected mode for COLORTERM={colorterm:?}, TERM={term:?}"
            );
        }
    }

    #[cfg(feature = "ascii")]
    #[test]
    fn text_output_options_resolve_auto_during_invocation_normalization() {
        let facts = color_facts(true, false, false, None, Some("xterm"));
        let args = TextOutputCliArgs {
            ascii_color: Some(crate::cli::TextColorMode::Auto),
            ..TextOutputCliArgs::default()
        };

        let resolved = resolve_text_output_options(
            RenderFormat::Ascii,
            &args,
            &ResolvedDestination::Stdout,
            &facts,
        )
        .expect("resolve text options");

        assert_eq!(resolved.color_mode, merman::ascii::AsciiColorMode::Ansi16);
    }

    #[cfg(feature = "ascii")]
    #[test]
    fn report_output_normalizes_auto_color_to_plain_for_every_host_context() {
        let args = TextOutputCliArgs {
            ascii_color: Some(crate::cli::TextColorMode::Auto),
            ascii_report: true,
            ..TextOutputCliArgs::default()
        };
        let cases = [
            (
                ResolvedDestination::Stdout,
                color_facts(
                    true,
                    false,
                    false,
                    Some("truecolor"),
                    Some("xterm-256color"),
                ),
            ),
            (
                ResolvedDestination::Stdout,
                color_facts(false, false, false, None, Some("xterm")),
            ),
            (
                ResolvedDestination::File(PathBuf::from("report.json")),
                color_facts(true, false, true, Some("truecolor"), Some("xterm-256color")),
            ),
            (
                ResolvedDestination::Stdout,
                color_facts(true, true, false, Some("truecolor"), Some("dumb")),
            ),
        ];

        for (destination, facts) in cases {
            let resolved =
                resolve_text_output_options(RenderFormat::Unicode, &args, &destination, &facts)
                    .expect("report auto color should normalize to plain");
            assert_eq!(resolved.color_mode, merman::ascii::AsciiColorMode::Plain);
        }
    }

    #[cfg(feature = "ascii")]
    #[test]
    fn report_output_rejects_every_explicit_styled_encoding() {
        for color_mode in [
            crate::cli::TextColorMode::Ansi16,
            crate::cli::TextColorMode::Ansi256,
            crate::cli::TextColorMode::Truecolor,
            crate::cli::TextColorMode::Html,
        ] {
            let args = TextOutputCliArgs {
                ascii_color: Some(color_mode),
                ascii_report: true,
                ..TextOutputCliArgs::default()
            };
            let error = resolve_text_output_options(
                RenderFormat::Ascii,
                &args,
                &ResolvedDestination::Stdout,
                &color_facts(true, false, false, Some("truecolor"), Some("xterm")),
            )
            .expect_err("styled report output must fail during invocation normalization");

            assert!(matches!(error, CliError::AsciiReportRequiresPlain));
        }
    }

    #[cfg(feature = "ascii")]
    #[test]
    fn text_output_options_resolve_cjk_width_profile() {
        let args = TextOutputCliArgs {
            ascii_width_profile: Some(crate::cli::TextWidthProfile::Cjk),
            ..TextOutputCliArgs::default()
        };

        let resolved = resolve_text_output_options(
            RenderFormat::Unicode,
            &args,
            &ResolvedDestination::Stdout,
            &facts(false),
        )
        .expect("resolve text options");

        assert_eq!(
            resolved.terminal_width_profile,
            merman::ascii::TerminalWidthProfile::Cjk
        );
    }

    #[cfg(feature = "ascii")]
    #[test]
    fn cli_node_padding_and_graph_spacing_resolve_independently() {
        let cli = Cli::try_parse_from([
            "merman-cli",
            "render",
            "-",
            "-f",
            "unicode",
            "--ascii-layout-profile",
            "compact",
            "--ascii-node-padding-y",
            "0",
            "--ascii-node-padding",
            "2",
            "--ascii-node-padding-x",
            "3",
            "--ascii-graph-padding-x",
            "5",
            "--ascii-graph-padding-y",
            "0",
        ])
        .expect("CLI accepts independent zero padding");
        let ResolvedInvocation::Render(render) =
            resolve(cli, &facts(false)).expect("resolve graph spacing")
        else {
            panic!("expected render invocation");
        };
        let options = match render.output {
            ResolvedOutput::Text { options, .. } => options,
            #[cfg(any(feature = "svg", feature = "png", feature = "jpeg", feature = "pdf"))]
            _ => panic!("expected text options"),
        };
        assert_eq!(
            options.layout_profile,
            merman::ascii::AsciiLayoutProfile::Compact
        );
        assert_eq!(options.box_border_padding, 2);
        assert_eq!(options.node_padding_x, Some(3));
        assert_eq!(options.node_padding_y, Some(0));
        assert_eq!(options.graph_padding_x, 5);
        assert_eq!(options.graph_padding_y, 0);
    }

    #[cfg(all(feature = "ascii", feature = "svg"))]
    #[test]
    fn graph_spacing_flags_require_text_output() {
        for flag in [
            "--ascii-node-padding",
            "--ascii-node-padding-x",
            "--ascii-node-padding-y",
            "--ascii-graph-padding-x",
            "--ascii-graph-padding-y",
        ] {
            let cli = Cli::try_parse_from(["merman-cli", "render", "-", "-f", "svg", flag, "0"])
                .expect("parse explicit zero spacing");
            let error = resolve(cli, &facts(false)).expect_err("SVG cannot ignore text spacing");
            assert!(
                error
                    .to_string()
                    .contains("text output options require --format ascii or --format unicode"),
                "{flag}: {error}"
            );
        }
    }

    #[cfg(feature = "ascii")]
    #[test]
    fn text_output_options_resolve_viewport_and_compact_profile() {
        let args = TextOutputCliArgs {
            ascii_max_width: Some(80),
            ascii_overflow: crate::cli::TextOverflowPolicy::Fallback,
            ascii_trim_trailing_spaces: true,
            ascii_layout_profile: crate::cli::TextLayoutProfile::Compact,
            ..TextOutputCliArgs::default()
        };
        let viewport = resolve_text_viewport_options(&args).expect("resolve viewport");
        assert_eq!(viewport.max_width, Some(80));
        assert_eq!(viewport.overflow, merman::ascii::OverflowPolicy::Fallback);
        assert_eq!(
            viewport.trim,
            merman::ascii::AsciiTrimPolicy::TrimTrailingSpaces
        );
        let options = resolve_text_output_options(
            RenderFormat::Ascii,
            &args,
            &ResolvedDestination::Stdout,
            &facts(false),
        )
        .expect("resolve compact options");
        assert_eq!(
            options.layout_profile,
            merman::ascii::AsciiLayoutProfile::Compact
        );
    }

    #[cfg(all(feature = "ascii", feature = "svg"))]
    #[test]
    fn explicit_text_modes_require_text_output_even_at_defaults() {
        let args = ["merman-cli", "render", "-", "-f", "svg"];
        let cli = Cli::try_parse_from(args).expect("parse without text options");
        assert!(resolve(cli, &facts(false)).is_ok());

        for (flag, mode) in [
            ("--ascii-overflow", "allow"),
            ("--ascii-layout-profile", "canonical"),
            ("--ascii-layout-profile", "compact"),
            ("--ascii-graph-presentation", "strict"),
            ("--ascii-graph-routing-space", "expand"),
        ] {
            let cli = Cli::try_parse_from(args.into_iter().chain([flag, mode]))
                .expect("parse with an explicit text mode");
            let error = resolve(cli, &facts(false)).expect_err("SVG cannot ignore a text mode");
            assert!(
                error
                    .to_string()
                    .contains("text output options require --format ascii or --format unicode"),
                "{flag}={mode}: {error}"
            );
        }
    }

    #[test]
    fn content_commands_resolve_one_canonical_resource_policy() {
        let cli = Cli::try_parse_from([
            "merman-cli",
            "parse",
            "-",
            "--resource-profile",
            "constrained",
            "--resource-limit",
            "max_source_bytes=17",
            "--resource-limit",
            "max_config_bytes=29",
        ])
        .expect("parse resource options");

        let ResolvedInvocation::Parse(resolved) =
            resolve(cli, &facts(false)).expect("resolve resource policy")
        else {
            panic!("expected parse invocation");
        };

        assert_eq!(
            resolved.resources.profile(),
            merman::model::resources::ResourceProfile::Constrained
        );
        assert_eq!(
            resolved
                .resources
                .input_policy()
                .value(merman::model::resources::InputResourceLimitId::MaxSourceBytes),
            Some(17)
        );
        assert_eq!(resolved.resources.files().config_bytes, Some(29));
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    #[test]
    fn render_common_owns_the_resolved_resource_policy() {
        let cli = Cli::try_parse_from([
            "merman-cli",
            "render",
            "-",
            "--resource-profile",
            "interactive",
            "--resource-limit",
            "max_source_bytes=31",
        ])
        .expect("parse render resource options");

        let ResolvedInvocation::Render(resolved) =
            resolve(cli, &facts(false)).expect("resolve render resources")
        else {
            panic!("expected render invocation");
        };

        assert_eq!(
            resolved.common.resources.profile(),
            merman::model::resources::ResourceProfile::Interactive
        );
        assert_eq!(
            resolved
                .common
                .resources
                .input_policy()
                .value(merman::model::resources::InputResourceLimitId::MaxSourceBytes),
            Some(31)
        );
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    #[test]
    fn render_resolves_the_host_operation_timeout() {
        let cli =
            Cli::try_parse_from(["merman-cli", "render", "-", "--operation-timeout-ms", "37"])
                .expect("parse operation timeout");

        let ResolvedInvocation::Render(resolved) =
            resolve(cli, &facts(false)).expect("resolve operation timeout")
        else {
            panic!("expected render invocation");
        };

        assert_eq!(
            resolved.common.operation_timeout,
            Some(Duration::from_millis(37))
        );
    }

    #[cfg(feature = "svg")]
    #[test]
    fn layout_resolves_the_same_host_operation_timeout() {
        let cli =
            Cli::try_parse_from(["merman-cli", "layout", "-", "--operation-timeout-ms", "39"])
                .expect("parse layout operation timeout");

        let ResolvedInvocation::Layout(resolved) =
            resolve(cli, &facts(false)).expect("resolve layout operation timeout")
        else {
            panic!("expected layout invocation");
        };

        assert_eq!(resolved.operation_timeout, Some(Duration::from_millis(39)));
    }

    #[cfg(feature = "svg")]
    #[test]
    fn layout_cli_theme_overrides_config_file_while_allowing_source_theme_override() {
        let directory = tempfile::tempdir().unwrap();
        let config_path = directory.path().join("config.json");
        std::fs::write(&config_path, r#"{"theme":"forest"}"#).unwrap();

        let layout_cli = Cli::try_parse_from([
            OsStr::new("merman-cli"),
            OsStr::new("layout"),
            OsStr::new("-"),
            OsStr::new("--theme"),
            OsStr::new("base"),
            OsStr::new("--config-file"),
            config_path.as_os_str(),
        ])
        .expect("parse layout options");
        let ResolvedInvocation::Layout(layout) =
            resolve(layout_cli, &facts(false)).expect("resolve layout options")
        else {
            panic!("expected layout invocation");
        };
        assert_eq!(layout.parse.theme.as_deref(), Some("base"));
        assert_eq!(
            layout.parse.theme_precedence,
            Some(merman::theme::ThemePrecedence::Source)
        );

        let parse_cli = Cli::try_parse_from([
            OsStr::new("merman-cli"),
            OsStr::new("parse"),
            OsStr::new("-"),
            OsStr::new("--theme"),
            OsStr::new("base"),
            OsStr::new("--config-file"),
            config_path.as_os_str(),
        ])
        .expect("parse parse options");
        let ResolvedInvocation::Parse(parsed) =
            resolve(parse_cli, &facts(false)).expect("resolve parse options")
        else {
            panic!("expected parse invocation");
        };

        let control = merman::OperationControl::new();
        let layout_site_config =
            crate::config::site_config_for_resolved(&layout.parse, &layout.resources, &control)
                .expect("resolve layout site config");
        let parse_site_config = crate::config::site_config_for(&parsed.parse, &parsed.resources)
            .expect("resolve parse site config");

        assert_eq!(layout_site_config.get_str("theme"), Some("base"));
        assert_eq!(layout_site_config.as_value(), parse_site_config.as_value());

        let engine = merman::MermaidEngine::new().with_site_config(
            merman::SourcePresentationConfig::from_config(layout_site_config),
        );
        let default_metadata = engine
            .parse_metadata_sync("flowchart TD\nA-->B\n")
            .expect("parse diagram without source theme");
        assert_eq!(
            default_metadata.effective_config.get_str("theme"),
            Some("base")
        );

        let source_override_metadata = engine
            .parse_metadata_sync("%%{init: {\"theme\": \"dark\"}}%%\nflowchart TD\nA-->B\n")
            .expect("parse diagram with source theme");
        assert_eq!(
            source_override_metadata.effective_config.get_str("theme"),
            Some("dark")
        );
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn batch_resolves_one_deadline_for_the_complete_generation() {
        let cli = Cli::try_parse_from([
            "merman-cli",
            "batch",
            "input.md",
            "--operation-timeout-ms",
            "41",
        ])
        .expect("parse batch operation timeout");

        let ResolvedInvocation::Batch(resolved) =
            resolve(cli, &facts(false)).expect("resolve batch operation timeout")
        else {
            panic!("expected batch invocation");
        };

        assert_eq!(
            resolved.common.operation_timeout,
            Some(Duration::from_millis(41))
        );
    }

    #[cfg(feature = "svg")]
    #[test]
    fn mmdc_resolves_the_same_host_operation_timeout() {
        let cli = Cli::try_parse_from([
            "merman-cli",
            "mmdc",
            "-i",
            "-",
            "-o",
            "-",
            "--operation-timeout-ms",
            "43",
        ])
        .expect("parse mmdc operation timeout");

        let ResolvedInvocation::Mmdc(resolved) =
            resolve(cli, &facts(false)).expect("resolve mmdc operation timeout")
        else {
            panic!("expected mmdc invocation");
        };

        assert_eq!(
            resolved.common.operation_timeout,
            Some(Duration::from_millis(43))
        );
    }

    #[cfg(feature = "rustdoc")]
    #[test]
    fn rustdoc_resolves_the_same_host_operation_timeout() {
        let cli = Cli::try_parse_from([
            "merman-cli",
            "rustdoc",
            "check",
            "--operation-timeout-ms",
            "47",
        ])
        .expect("parse Rustdoc operation timeout");

        let ResolvedInvocation::Rustdoc(resolved) =
            resolve(cli, &facts(false)).expect("resolve Rustdoc operation timeout")
        else {
            panic!("expected Rustdoc invocation");
        };

        assert_eq!(resolved.operation_timeout, Some(Duration::from_millis(47)));
    }

    #[test]
    fn resource_overrides_reject_unknown_and_duplicate_stable_ids() {
        let unknown = Cli::try_parse_from([
            "merman-cli",
            "parse",
            "-",
            "--resource-limit",
            "future_limit=1",
        ])
        .expect("parse unknown resource id");
        let error = resolve(unknown, &facts(false)).expect_err("unknown id must fail");
        assert!(
            error.to_string().contains("future_limit"),
            "unexpected error: {error}"
        );

        let duplicate = Cli::try_parse_from([
            "merman-cli",
            "parse",
            "definitely-missing.mmd",
            "--resource-limit",
            "max_source_bytes=17",
            "--resource-limit",
            "max_source_bytes=23",
        ])
        .expect("parse duplicate resource ids");
        let error = resolve(duplicate, &facts(false)).expect_err("duplicate id must fail");
        assert!(
            error.to_string().contains("max_source_bytes")
                && error.to_string().contains("specified more than once"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn removed_source_limit_alias_is_not_parsed() {
        assert!(
            Cli::try_parse_from(["merman-cli", "parse", "-", "--max-source-bytes", "23"]).is_err()
        );
    }

    #[cfg(all(
        feature = "parallel-markdown",
        any(feature = "png", feature = "jpeg", feature = "pdf")
    ))]
    #[test]
    fn removed_encoding_budget_aliases_are_not_parsed() {
        for option in [
            "--encoding-parallel-budget-mib",
            "--encoding-memory-budget-mib",
        ] {
            assert!(
                Cli::try_parse_from(["merman-cli", "batch", "input.md", option, "7"]).is_err(),
                "{option} must be replaced by --resource-limit"
            );
        }
    }

    #[cfg(feature = "parallel-markdown")]
    #[test]
    fn batch_jobs_use_the_profile_default_and_maximum() {
        let defaulted = Cli::try_parse_from([
            "merman-cli",
            "batch",
            "input.md",
            "--resource-profile",
            "constrained",
        ])
        .expect("parse constrained batch");
        let ResolvedInvocation::Batch(defaulted) =
            resolve(defaulted, &facts(false)).expect("resolve constrained batch")
        else {
            panic!("expected batch invocation");
        };
        assert_eq!(defaulted.jobs, 1);

        let exact = Cli::try_parse_from([
            "merman-cli",
            "batch",
            "input.md",
            "--resource-profile",
            "constrained",
            "--jobs",
            "2",
        ])
        .expect("parse jobs at profile maximum");
        let ResolvedInvocation::Batch(exact) =
            resolve(exact, &facts(false)).expect("profile maximum should be accepted")
        else {
            panic!("expected batch invocation");
        };
        assert_eq!(exact.jobs, 2);

        let excessive = Cli::try_parse_from([
            "merman-cli",
            "batch",
            "input.md",
            "--resource-profile",
            "constrained",
            "--jobs",
            "3",
        ])
        .expect("parse excessive jobs");
        let error = resolve(excessive, &facts(false)).expect_err("profile maximum must apply");
        assert!(
            error.to_string().contains("resolved maximum of 2"),
            "unexpected error: {error}"
        );
    }

    #[cfg(feature = "parallel-markdown")]
    #[test]
    fn scheduling_weight_uses_the_unified_resource_override() {
        let cli = Cli::try_parse_from([
            "merman-cli",
            "batch",
            "input.md",
            "--resource-limit",
            "max_scheduling_weight_bytes=7340032",
        ])
        .expect("parse scheduling weight");

        let ResolvedInvocation::Batch(resolved) =
            resolve(cli, &facts(false)).expect("resolve scheduling weight")
        else {
            panic!("expected batch invocation");
        };

        assert_eq!(
            resolved.common.resources.batch().scheduling_weight_bytes,
            Some(7 * 1024 * 1024)
        );
    }

    #[test]
    fn native_content_commands_require_explicit_terminal_input() {
        let assert_missing = |command: &'static str| {
            let cli = Cli::try_parse_from(["merman-cli", command]).expect("parse command");
            let error = resolve(cli, &facts(true)).expect_err("terminal input should be explicit");
            assert!(
                matches!(
                    error,
                    CliError::MissingInput {
                        command: missing_command
                    } if missing_command == command
                ),
                "unexpected error for {command}: {error}"
            );
        };

        for command in ["detect", "parse"] {
            assert_missing(command);
        }
        #[cfg(feature = "svg")]
        assert_missing("layout");
        #[cfg(feature = "analysis")]
        assert_missing("lint");
        #[cfg(feature = "fixes")]
        assert_missing("fix");
    }

    #[test]
    fn native_content_commands_use_non_terminal_stdin_when_omitted() {
        for command in ["detect", "parse"] {
            let cli = Cli::try_parse_from(["merman-cli", command]).expect("parse command");
            resolve(cli, &facts(false)).expect("piped stdin should be selected");
        }
    }

    #[cfg(all(
        feature = "system-clock",
        feature = "system-timezone",
        feature = "system-random"
    ))]
    #[test]
    fn native_runtime_accepts_fixed_overrides() {
        let cli = Cli::try_parse_from([
            "merman-cli",
            "parse",
            "-",
            "--runtime",
            "native",
            "--fixed-local-offset-minutes",
            "480",
        ])
        .expect("parse command");
        resolve(cli, &facts(false)).expect("fixed values may override native adapters");
    }
}
