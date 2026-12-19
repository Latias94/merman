#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
use super::EmbeddedImageCliArgs;
#[cfg(feature = "native-fonts")]
use super::FontCliArgs;
#[cfg(feature = "pdf")]
use super::PdfCliArgs;
#[cfg(any(feature = "png", feature = "jpeg"))]
use super::RasterCliArgs;
use super::parsers::*;
use super::{
    MathRendererKind, OperationCliArgs, ResourceCliArgs, RuntimeCliArgs, SvgPipelineKind,
    native_only_render_format,
};
use clap::builder::{PossibleValue, PossibleValuesParser, TypedValueParser};
use clap::{Args as ClapArgs, ValueEnum, ValueHint};
use std::path::PathBuf;

#[cfg(feature = "svg")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum MmdcTheme {
    #[default]
    Default,
    Forest,
    Dark,
    Neutral,
}

#[cfg(feature = "svg")]
impl MmdcTheme {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Forest => "forest",
            Self::Dark => "dark",
            Self::Neutral => "neutral",
        }
    }
}

#[cfg(feature = "svg")]
#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct MmdcParseCliArgs {
    /// JSON Mermaid configuration file.
    #[arg(
        short = 'c',
        long = "configFile",
        alias = "config-file",
        value_hint = ValueHint::FilePath,
        help_heading = "mmdc-compatible export",
        hide_short_help = true
    )]
    pub(crate) config_file: Option<PathBuf>,

    /// Official Mermaid CLI theme selector.
    ///
    /// The accepted values stay pinned to the upstream mmdc contract.
    #[arg(
        short = 't',
        long,
        value_enum,
        num_args = 0..=1,
        default_missing_value = "default",
        help_heading = "mmdc-compatible export"
    )]
    pub(crate) theme: Option<MmdcTheme>,

    #[command(flatten)]
    pub(crate) runtime: RuntimeCliArgs,
}

#[cfg(feature = "svg")]
#[derive(Debug, Clone, ClapArgs)]
pub(crate) struct MmdcRenderCliArgs {
    #[cfg(feature = "native-fonts")]
    #[command(flatten)]
    pub(crate) fonts: FontCliArgs,

    /// Math renderer override. Unspecified uses the compiled default.
    #[arg(
        long = "math-renderer",
        value_enum,
        help_heading = "Merman renderer controls",
        hide_short_help = true
    )]
    pub(crate) math_renderer: Option<MathRendererKind>,

    /// Width of the page.
    #[arg(
        short = 'w',
        long = "width",
        value_parser = parse_mmdc_positive_integer,
        default_value_t = 800.0,
        help_heading = "mmdc-compatible export",
        hide_short_help = true
    )]
    pub(crate) container_width: f64,

    /// Height of the page.
    #[arg(
        short = 'H',
        long = "height",
        value_parser = parse_mmdc_positive_integer,
        default_value_t = 600.0,
        help_heading = "mmdc-compatible export",
        hide_short_help = true
    )]
    pub(crate) container_height: f64,

    /// Root SVG id and internal marker prefix.
    #[arg(
        short = 'I',
        long = "svgId",
        alias = "svg-id",
        help_heading = "mmdc-compatible export",
        hide_short_help = true
    )]
    pub(crate) svg_id: Option<String>,

    /// Stabilize rough/hand-drawn rendering where supported.
    #[arg(
        long = "hand-drawn-seed",
        help_heading = "Deterministic rendering",
        hide_short_help = true
    )]
    pub(crate) hand_drawn_seed: Option<u64>,
}

#[cfg(feature = "svg")]
impl Default for MmdcRenderCliArgs {
    fn default() -> Self {
        Self {
            math_renderer: None,
            container_width: 800.0,
            container_height: 600.0,
            svg_id: None,
            hand_drawn_seed: None,
            #[cfg(feature = "native-fonts")]
            fonts: FontCliArgs::default(),
        }
    }
}

#[cfg(feature = "svg")]
#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct MmdcArgs {
    #[cfg(feature = "outlined-svg")]
    #[command(flatten)]
    pub(crate) outlines: super::SvgOutlineCliArgs,

    /// Input Mermaid file. Use `-` for stdin.
    #[arg(
        short = 'i',
        long = "input",
        value_name = "INPUT",
        value_hint = ValueHint::FilePath,
        help_heading = "mmdc-compatible export"
    )]
    pub(crate) input_file: Option<PathBuf>,

    /// Output file. Use `-` for stdout.
    #[arg(
        short = 'o',
        long = "output",
        alias = "out",
        value_name = "OUTPUT",
        value_hint = ValueHint::FilePath,
        help_heading = "mmdc-compatible export"
    )]
    pub(crate) output: Option<PathBuf>,

    #[cfg(feature = "markdown")]
    /// Output artefacts directory for Markdown input.
    #[arg(
        short = 'a',
        long = "artefacts",
        alias = "artifacts",
        value_hint = ValueHint::DirPath,
        help_heading = "Markdown batch export",
        hide_short_help = true
    )]
    pub(crate) artefacts: Option<PathBuf>,

    #[cfg(feature = "parallel-markdown")]
    /// Parallel jobs for Markdown input. Defaults and maxima come from the resource profile.
    #[arg(
        short = 'j',
        long = "jobs",
        value_parser = parse_positive_usize,
        help_heading = "Markdown batch export",
        hide_short_help = true
    )]
    pub(crate) jobs: Option<usize>,

    /// Output format. Defaults to the output extension, then SVG.
    #[arg(
        short = 'e',
        long = "outputFormat",
        alias = "output-format",
        visible_alias = "format",
        value_parser = mmdc_output_format_value_parser(),
        help_heading = "mmdc-compatible export"
    )]
    pub(crate) output_format: Option<MmdcOutputFormat>,

    /// SVG consumer: parity (default), static for fixed markup, or resvg-safe for resvg/usvg.
    ///
    /// Readable only adds text fallbacks for consumers that ignore HTML labels and can show
    /// duplicate text in browsers. mmdc PNG/JPEG/PDF use resvg-safe with the complete palette.
    #[arg(
        long = "svg-pipeline",
        value_enum,
        help_heading = "Merman renderer controls",
        hide_short_help = true
    )]
    pub(crate) svg_pipeline: Option<SvgPipelineKind>,

    #[command(flatten)]
    pub(crate) selection: super::LayoutSelectionArgs,

    #[command(flatten)]
    pub(crate) profile: super::SvgProfileCliArgs,

    /// Use strict (default) to reject unavailable math, source-text to show its source, or drop to omit it.
    #[arg(
        long,
        value_enum,
        hide_short_help = true,
        help_heading = "Merman renderer controls"
    )]
    pub(crate) native_math_fallback: Option<super::NativeMathFallbackKind>,

    /// Background color for the selected rendered output. `mmdc` defaults to white.
    #[arg(
        short = 'b',
        long = "backgroundColor",
        alias = "background-color",
        alias = "background",
        help_heading = "mmdc-compatible export"
    )]
    pub(crate) background_color: Option<String>,

    /// CSS file injected into SVG output before export.
    #[arg(
        short = 'C',
        long = "cssFile",
        alias = "css-file",
        value_hint = ValueHint::FilePath,
        help_heading = "Mermaid configuration",
        hide_short_help = true
    )]
    pub(crate) css_file: Option<PathBuf>,

    #[cfg(feature = "pdf")]
    /// Scale PDF to fit chart. Accepted for mmdc compatibility.
    #[arg(
        short = 'f',
        long = "pdfFit",
        alias = "pdf-fit",
        help_heading = "mmdc-compatible export",
        hide_short_help = true
    )]
    pub(crate) pdf_fit: bool,

    /// Suppress non-error log output.
    #[arg(short = 'q', long = "quiet", help_heading = "mmdc-compatible export")]
    pub(crate) quiet: bool,

    /// JSON Puppeteer configuration file. Accepted for mmdc compatibility.
    #[arg(
        short = 'p',
        long = "puppeteerConfigFile",
        alias = "puppeteer-config-file",
        value_hint = ValueHint::FilePath,
        help_heading = "Accepted browser compatibility flags",
        hide_short_help = true
    )]
    pub(crate) puppeteer_config_file: Option<PathBuf>,

    #[cfg(feature = "png")]
    #[command(flatten)]
    pub(crate) raster: RasterCliArgs,

    #[cfg(feature = "pdf")]
    #[command(flatten)]
    pub(crate) pdf: PdfCliArgs,

    #[cfg(any(feature = "png", feature = "pdf"))]
    #[command(flatten)]
    pub(crate) embedded_images: EmbeddedImageCliArgs,

    #[cfg(feature = "icons")]
    #[command(flatten)]
    pub(crate) icons: MmdcIconCliArgs,

    #[command(flatten)]
    pub(crate) parse: MmdcParseCliArgs,

    #[command(flatten)]
    pub(crate) render: MmdcRenderCliArgs,

    #[command(flatten)]
    pub(crate) resources: ResourceCliArgs,

    #[command(flatten)]
    pub(crate) operation: OperationCliArgs,
}

#[cfg(feature = "icons")]
#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct MmdcIconCliArgs {
    #[cfg(feature = "network-icons")]
    /// Allow icon pack loading from HTTP(S) URLs.
    #[arg(
        long = "allow-network",
        help_heading = "Icon packs",
        hide_short_help = true
    )]
    pub(crate) allow_network: bool,

    #[cfg(feature = "network-icons")]
    /// Allow explicitly configured icon URLs to resolve to private or loopback addresses.
    #[arg(
        long = "allow-private-network",
        requires = "allow_network",
        help_heading = "Icon packs",
        hide_short_help = true
    )]
    pub(crate) allow_private_network: bool,

    /// Iconify package names.
    #[arg(
        long = "iconPacks",
        alias = "icon-packs",
        num_args = 1..,
        help_heading = "Icon packs",
        hide_short_help = true
    )]
    pub(crate) icon_packs: Vec<String>,

    /// Iconify prefix#url definitions.
    #[arg(
        long = "iconPacksNamesAndUrls",
        alias = "icon-packs-names-and-urls",
        num_args = 1..,
        help_heading = "Icon packs",
        hide_short_help = true
    )]
    pub(crate) icon_packs_names_and_urls: Vec<String>,
}

#[cfg(feature = "svg")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum MmdcOutputFormat {
    #[default]
    Svg,
    #[cfg(feature = "png")]
    Png,
    #[cfg(feature = "pdf")]
    Pdf,
}

#[cfg(feature = "svg")]
#[derive(Clone)]
struct MmdcOutputFormatParser {
    values: PossibleValuesParser,
}

#[cfg(feature = "svg")]
impl TypedValueParser for MmdcOutputFormatParser {
    type Value = MmdcOutputFormat;

    fn parse_ref(
        &self,
        command: &clap::Command,
        argument: Option<&clap::Arg>,
        value: &std::ffi::OsStr,
    ) -> Result<Self::Value, clap::Error> {
        if let Some(format) = value.to_str().and_then(native_only_render_format) {
            let message = if format.compiled().is_some() {
                format!(
                    "`mmdc` does not support `{}` output\n\nhelp: use `merman-cli render -f {} ...`",
                    format.canonical, format.canonical
                )
            } else {
                format!(
                    "`mmdc` does not support `{}` output, and native `{}` output is unavailable because this binary was built without the `{}` feature",
                    format.canonical, format.canonical, format.feature
                )
            };
            return Err(
                clap::Error::raw(clap::error::ErrorKind::InvalidValue, message).with_cmd(command),
            );
        }

        let value = self.values.parse_ref(command, argument, value)?;
        match value.as_str() {
            "svg" => Ok(MmdcOutputFormat::Svg),
            #[cfg(feature = "png")]
            "png" => Ok(MmdcOutputFormat::Png),
            #[cfg(feature = "pdf")]
            "pdf" => Ok(MmdcOutputFormat::Pdf),
            _ => unreachable!("possible values and mmdc formats must stay aligned"),
        }
    }

    fn possible_values(&self) -> Option<Box<dyn Iterator<Item = PossibleValue> + '_>> {
        self.values.possible_values()
    }
}

#[cfg(feature = "svg")]
fn mmdc_output_format_value_parser() -> MmdcOutputFormatParser {
    let values = vec![
        PossibleValue::new("svg"),
        #[cfg(feature = "png")]
        PossibleValue::new("png"),
        #[cfg(feature = "pdf")]
        PossibleValue::new("pdf"),
    ];
    MmdcOutputFormatParser {
        values: PossibleValuesParser::new(values),
    }
}
