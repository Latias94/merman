mod analysis;
#[cfg(any(feature = "svg", feature = "ascii"))]
mod render;
#[cfg(test)]
mod tests;

use analysis::*;
#[cfg(all(test, feature = "native-fonts"))]
pub(crate) use render::resolve_mermaid_font_context;
#[cfg(any(feature = "svg", feature = "ascii"))]
use render::*;

#[cfg(feature = "shell-completions")]
use crate::cli::CompletionArgs;
#[cfg(feature = "fixes")]
use crate::cli::FixArgs;
#[cfg(feature = "svg")]
use crate::cli::LayoutArgs;
#[cfg(any(feature = "svg", feature = "ascii"))]
use crate::cli::NativeThemeCliArgs;
#[cfg(feature = "markdown")]
use crate::cli::RenderFormat;
#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
use crate::cli::RenderInputKind;
#[cfg(all(
    feature = "system-clock",
    feature = "system-timezone",
    feature = "system-random"
))]
use crate::cli::RuntimePolicyKind;
#[cfg(any(feature = "svg", feature = "ascii"))]
use crate::cli::SourceCliArgs;
#[cfg(any(feature = "svg", feature = "ascii"))]
use crate::cli::ThemeCommand;
use crate::cli::{
    CapabilitiesArgs, Cli, DetectArgs, ParseArgs, ParseCliArgs, RawCommand, ResourceCliArgs,
    RuntimeCliArgs,
};
#[cfg(feature = "analysis")]
use crate::cli::{LintArgs, LintRulesArgs};
#[cfg(feature = "rustdoc")]
use crate::cli::{RustdocArgs, RustdocCommand};
use crate::error::CliError;
use crate::resources::ResolvedResourcePolicy;
use merman::model::runtime::RuntimePolicy;
#[cfg(feature = "fixes")]
use std::collections::BTreeSet;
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
    #[cfg(feature = "ascii")]
    pub(crate) windows_vt: bool,
    #[cfg(feature = "ascii")]
    pub(crate) wt_session: bool,
}

#[derive(Debug)]
pub(crate) enum ResolvedInvocation {
    Capabilities(CapabilitiesArgs),
    Detect(Box<ResolvedDetect>),
    Parse(Box<ResolvedParse>),
    #[cfg(feature = "svg")]
    Layout(Box<ResolvedLayout>),
    #[cfg(any(feature = "svg", feature = "ascii"))]
    ThemeList {
        json: bool,
        color: bool,
    },
    #[cfg(any(feature = "svg", feature = "ascii"))]
    ThemeExport {
        preset: merman::theme::BuiltinPreset,
        minimal: bool,
        output: ResolvedDestination,
    },
    #[cfg(any(feature = "svg", feature = "ascii"))]
    ThemeCheck(Box<ResolvedThemeCheck>),
    #[cfg(feature = "analysis")]
    Lint(Box<ResolvedLint>),
    #[cfg(feature = "fixes")]
    Fix(Box<ResolvedFix>),
    #[cfg(feature = "analysis")]
    LintRules(LintRulesArgs),
    #[cfg(any(feature = "svg", feature = "ascii"))]
    Render(Box<ResolvedSingleRender>),
    #[cfg(feature = "markdown")]
    Batch(Box<ResolvedBatchRender>),
    #[cfg(feature = "svg")]
    Mmdc(Box<ResolvedMmdcRender>),
    #[cfg(feature = "rustdoc")]
    Rustdoc(Box<ResolvedRustdoc>),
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
    pub(crate) jobs: usize,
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
    pub(crate) explain_layout: bool,
    pub(crate) input: ResolvedInput,
    pub(crate) pretty: bool,
    pub(crate) snapshot: bool,
    pub(crate) operation_timeout: Option<Duration>,
    pub(crate) parse: ResolvedParseOptions,
    pub(crate) render: ResolvedRenderOptions,
    pub(crate) resources: ResolvedResourcePolicy,
}

#[cfg(any(feature = "svg", feature = "ascii"))]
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
    pub(crate) fixes: BTreeSet<merman_analysis::FixId>,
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
    #[cfg(any(feature = "svg", feature = "ascii"))]
    pub(crate) fn explain_label(&self) -> String {
        match self.file() {
            None => "<stdin>".to_owned(),
            Some(path) => path
                .file_name()
                .map(|name| {
                    name.to_string_lossy()
                        .escape_debug()
                        .to_string()
                        .replace(']', "\\]")
                })
                .unwrap_or_else(|| "<input>".to_owned()),
        }
    }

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

#[cfg(feature = "ascii")]
#[derive(Debug, Clone)]
pub(crate) struct ResolvedTextOutput {
    pub(crate) destination: ResolvedDestination,
    pub(crate) options: merman::ascii::AsciiRenderOptions,
    pub(crate) resources: merman::ascii::AsciiResourcePolicy,
    pub(crate) viewport: merman::ascii::AsciiViewportPolicy,
    pub(crate) report: bool,
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[derive(Debug, Clone)]
pub(crate) enum ResolvedOutput {
    #[cfg(feature = "svg")]
    Svg {
        destination: ResolvedDestination,
        pipeline: Option<crate::cli::SvgPipelineKind>,
    },
    #[cfg(feature = "draw-list")]
    DrawListJson {
        destination: ResolvedDestination,
        expand_markers: bool,
    },
    #[cfg(feature = "draw-list")]
    DrawListBin {
        destination: ResolvedDestination,
        expand_markers: bool,
    },
    #[cfg(feature = "outlined-svg")]
    OutlinedSvg { destination: ResolvedDestination },
    #[cfg(feature = "ascii")]
    Text(Box<ResolvedTextOutput>),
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
            #[cfg(feature = "draw-list")]
            Self::DrawListJson { destination, .. } | Self::DrawListBin { destination, .. } => {
                destination
            }
            #[cfg(feature = "outlined-svg")]
            Self::OutlinedSvg { destination } => destination,
            #[cfg(feature = "ascii")]
            Self::Text(text) => &text.destination,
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
            #[cfg(feature = "draw-list")]
            Self::DrawListJson { .. } => RenderFormat::DrawListJson,
            #[cfg(feature = "draw-list")]
            Self::DrawListBin { .. } => RenderFormat::DrawListBin,
            #[cfg(feature = "outlined-svg")]
            Self::OutlinedSvg { .. } => RenderFormat::Svg,
            #[cfg(feature = "ascii")]
            Self::Text(_) => {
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
    #[cfg(feature = "jpeg")]
    pub(crate) jpeg_quality: Option<u8>,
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
            #[cfg(feature = "jpeg")]
            jpeg_quality: None,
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
    pub(crate) explain_label: Option<String>,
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
    #[cfg(feature = "native-fonts")]
    pub(crate) warn_on_font_fallback: bool,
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
    pub(crate) requested_svg_profile: crate::cli::SvgProfileKind,
    pub(crate) explicit_svg_pipeline: bool,
    pub(crate) native_math_fallback: merman::svg::NativeMathFallbackPolicy,
    pub(crate) layout_backend: Option<String>,
    pub(crate) prefer_shoal: Option<bool>,
    pub(crate) compatibility_policy: merman::CompatibilityPolicy,
    #[cfg(feature = "layout-shoal")]
    pub(crate) preview_frame_in: Option<PathBuf>,
    #[cfg(feature = "layout-shoal")]
    pub(crate) preview_frame_out: Option<PathBuf>,
    #[cfg(feature = "native-fonts")]
    pub(crate) fonts: crate::cli::FontCliArgs,
    #[cfg(feature = "native-fonts")]
    pub(crate) font_context: ResolvedFontContext,
    pub(crate) font_family: Option<String>,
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
        automatic: bool,
    },
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    RawSvg {
        use_system: bool,
    },
}

#[cfg(feature = "icons")]
#[derive(Debug, Clone, Default)]
pub(crate) struct ResolvedIconSources {
    pub(crate) flags: IconFlagNames,
    pub(crate) packages: Vec<String>,
    pub(crate) named_sources: Vec<String>,
    #[cfg(feature = "network-icons")]
    pub(crate) allow_network: bool,
    #[cfg(feature = "network-icons")]
    pub(crate) allow_private_network: bool,
}

#[cfg(feature = "icons")]
#[derive(Debug, Clone, Copy)]
pub(crate) struct IconFlagNames {
    pub(crate) package: &'static str,
    pub(crate) source: &'static str,
}

#[cfg(feature = "icons")]
impl IconFlagNames {
    pub(crate) const MMDC: Self = Self {
        package: "--iconPacks",
        source: "--iconPacksNamesAndUrls",
    };
}

#[cfg(feature = "icons")]
impl Default for IconFlagNames {
    fn default() -> Self {
        Self {
            package: "--icon-pack",
            source: "--icon-pack-source",
        }
    }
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
    pub(crate) link_relocation: Option<crate::markdown::MarkdownLinkRelocation>,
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
        RawCommand::Detect(args) => normalize_detect(*args, facts)
            .map(|resolved| ResolvedInvocation::Detect(Box::new(resolved))),
        RawCommand::Parse(args) => normalize_parse(*args, facts)
            .map(|resolved| ResolvedInvocation::Parse(Box::new(resolved))),
        #[cfg(feature = "svg")]
        RawCommand::Layout(args) => normalize_layout(*args, facts)
            .map(|resolved| ResolvedInvocation::Layout(Box::new(resolved))),
        #[cfg(any(feature = "svg", feature = "ascii"))]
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
            ThemeCommand::Check(args) => Ok(ResolvedInvocation::ThemeCheck(Box::new(
                ResolvedThemeCheck {
                    input: resolve_native_input(
                        args.input,
                        facts.stdin_is_terminal,
                        "theme check",
                    )?,
                    operation_timeout: args.operation.timeout_ms.map(Duration::from_millis),
                    appearance: args.appearance,
                    strict_contrast: args.strict_contrast,
                    json: args.json,
                },
            ))),
        },
        #[cfg(feature = "analysis")]
        RawCommand::Lint(args) => normalize_lint(*args, facts)
            .map(|resolved| ResolvedInvocation::Lint(Box::new(resolved))),
        #[cfg(feature = "fixes")]
        RawCommand::Fix(args) => {
            normalize_fix(*args, facts).map(|resolved| ResolvedInvocation::Fix(Box::new(resolved)))
        }
        #[cfg(feature = "analysis")]
        RawCommand::LintRules(args) => {
            validate_analysis_output(args.format, args.pretty)?;
            Ok(ResolvedInvocation::LintRules(args))
        }
        #[cfg(any(feature = "svg", feature = "ascii"))]
        RawCommand::Render(args) => normalize_render(*args, facts)
            .map(|resolved| ResolvedInvocation::Render(Box::new(resolved))),
        #[cfg(feature = "markdown")]
        RawCommand::Batch(args) => normalize_batch(*args, facts)
            .map(|resolved| ResolvedInvocation::Batch(Box::new(resolved))),
        #[cfg(feature = "svg")]
        RawCommand::Mmdc(args) => normalize_mmdc(*args, facts)
            .map(|resolved| ResolvedInvocation::Mmdc(Box::new(resolved))),
        #[cfg(feature = "rustdoc")]
        RawCommand::Rustdoc(args) => {
            normalize_rustdoc(*args).map(|resolved| ResolvedInvocation::Rustdoc(Box::new(resolved)))
        }
        #[cfg(feature = "shell-completions")]
        RawCommand::Completion(args) => Ok(ResolvedInvocation::Completion(args)),
    }
}

pub(super) fn resolve_runtime_policy(args: &RuntimeCliArgs) -> Result<RuntimePolicy, CliError> {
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

pub(super) fn validate_runtime_args(args: &RuntimeCliArgs) -> Result<(), CliError> {
    resolve_runtime_policy(args).map(|_| ())
}

#[cfg(any(feature = "svg", feature = "ascii"))]
pub(super) fn resolve_render_runtime_policy(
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

pub(super) fn resolve_resource_policy(
    args: ResourceCliArgs,
) -> Result<ResolvedResourcePolicy, CliError> {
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

pub(super) fn apply_resource_override(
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

pub(super) fn resolve_native_input(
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
pub(super) fn working_directory(facts: &InvocationFacts) -> Result<&Path, CliError> {
    facts.cwd.as_deref().ok_or_else(|| {
        CliError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "current working directory is unavailable",
        ))
    })
}

#[cfg(feature = "analysis")]
pub(super) fn resolve_native_input_with_named_stdin(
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
