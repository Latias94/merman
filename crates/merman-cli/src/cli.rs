mod analysis;
#[cfg(feature = "svg")]
mod mmdc;
mod parsers;
#[cfg(any(feature = "svg", feature = "ascii"))]
mod render;

#[cfg(all(
    test,
    any(feature = "svg", feature = "pdf", feature = "png", feature = "jpeg")
))]
mod tests;

pub(crate) use analysis::*;
#[cfg(feature = "svg")]
pub(crate) use mmdc::*;
pub(crate) use parsers::ResourceProfile;
#[cfg(any(feature = "svg", feature = "ascii"))]
pub(crate) use render::*;

#[cfg(any(feature = "svg", feature = "ascii"))]
use clap::builder::TypedValueParser;
use clap::{Args as ClapArgs, Parser, Subcommand, ValueEnum, ValueHint};
use merman::model::time::CivilDate;
#[cfg(feature = "svg")]
use merman::theme::Color;
#[cfg(any(feature = "svg", feature = "ascii"))]
use merman::theme::{Appearance, ThemePrecedence};
use parsers::*;
use std::path::PathBuf;

pub(crate) const MAX_FIXED_UNIX_MILLIS: i64 = 8_640_000_000_000_000;

#[derive(Debug, Parser)]
#[command(
    name = "merman-cli",
    version,
    propagate_version = true,
    disable_help_subcommand = true,
    subcommand_required = true,
    arg_required_else_help = true,
    override_usage = "merman-cli <COMMAND> [ARGS]",
    about = "Headless Mermaid CLI with parse, analysis, and optional rendering capabilities.",
    long_about = "Headless Mermaid CLI with parse, analysis, and optional rendering capabilities.\n\nThe commands and formats shown below are exactly those compiled into this artifact. Use `capabilities --json` for the machine-readable capability contract."
)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: RawCommand,
}

#[derive(Debug, Subcommand)]
pub(crate) enum RawCommand {
    #[cfg(any(feature = "svg", feature = "ascii"))]
    /// Render one Mermaid diagram with Merman's native interface.
    Render(Box<RenderArgs>),
    #[cfg(feature = "markdown")]
    /// Render every Mermaid diagram in one Markdown document.
    Batch(Box<BatchArgs>),
    #[cfg(feature = "analysis")]
    /// Analyze Mermaid source and print diagnostics JSON or text.
    Lint(Box<LintArgs>),
    #[cfg(feature = "fixes")]
    /// Apply non-conflicting diagnostics fixes to Mermaid or Markdown source.
    Fix(Box<FixArgs>),
    #[cfg(feature = "analysis")]
    /// List lint rule metadata.
    LintRules(LintRulesArgs),
    #[cfg(feature = "svg")]
    /// Render through the pinned mmdc-compatible interface.
    Mmdc(Box<MmdcArgs>),
    #[cfg(feature = "rustdoc")]
    /// Build or check committed static Mermaid fragments for Rustdoc.
    Rustdoc(Box<RustdocArgs>),
    /// Detect the Mermaid diagram type.
    Detect(Box<DetectArgs>),
    /// Parse Mermaid source and print the semantic JSON model.
    Parse(Box<ParseArgs>),
    #[cfg(feature = "svg")]
    /// Parse and layout Mermaid source, then print layout JSON.
    Layout(Box<LayoutArgs>),
    #[cfg(any(feature = "svg", feature = "ascii"))]
    /// List, export, or check native theme documents.
    Theme(ThemeArgs),
    /// Print the compiled capabilities from the canonical capability descriptor.
    Capabilities(CapabilitiesArgs),
    #[cfg(feature = "shell-completions")]
    /// Generate shell completion scripts.
    Completion(CompletionArgs),
}

#[derive(Debug, ClapArgs)]
pub(crate) struct CapabilitiesArgs {
    /// Emit the machine-readable capability document.
    #[arg(long)]
    pub(crate) json: bool,
}

#[derive(Debug, Clone, ClapArgs)]
pub(crate) struct ResourceCliArgs {
    /// Resource policy for input, semantic models, output, and CLI acquisition.
    ///
    /// Use interactive for cooperative editor-like workloads, constrained for
    /// untrusted or multi-tenant input, and trusted-native for controlled local
    /// workloads. Unbounded-for-trusted-input removes all policy budgets, retaining
    /// hard implementation and protocol guards. Use --resource-limit for a scoped increase.
    #[arg(
        long = "resource-profile",
        value_parser = resource_profile_value_parser(),
        default_value_t = merman::model::resources::CLI_DEFAULT_RESOURCE_PROFILE,
        help_heading = "Resource controls",
        hide_short_help = true
    )]
    pub(crate) profile: ResourceProfile,

    /// Override a resource budget as STABLE_ID=POSITIVE_U64. Can be repeated.
    #[arg(
        long = "resource-limit",
        value_name = "STABLE_ID=POSITIVE_U64",
        value_parser = parse_resource_limit_override,
        help_heading = "Resource controls",
        hide_short_help = true
    )]
    pub(crate) limits: Vec<ResourceLimitOverride>,
}

impl Default for ResourceCliArgs {
    fn default() -> Self {
        Self {
            profile: merman::model::resources::CLI_DEFAULT_RESOURCE_PROFILE,
            limits: Vec::new(),
        }
    }
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[derive(Debug, Clone, Copy, ClapArgs, Default)]
pub(crate) struct OperationCliArgs {
    /// Cancel the complete command operation after this many milliseconds.
    ///
    /// The deadline starts before input acquisition and covers generation, rendering, and
    /// publication. Omit this option for no deadline. Zero cancels at the first cooperative
    /// checkpoint. Resource budgets are independent; an unbounded resource profile does not
    /// disable this deadline. Blocking backend calls return to a checkpoint before cancellation.
    #[arg(
        long = "operation-timeout-ms",
        value_name = "MILLISECONDS",
        help_heading = "Operation control",
        hide_short_help = true
    )]
    pub(crate) timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, ClapArgs)]
pub(crate) struct DetectResourceCliArgs {
    /// Resource policy used to bound source acquisition.
    #[arg(
        long = "resource-profile",
        value_parser = resource_profile_value_parser(),
        default_value_t = merman::model::resources::CLI_DEFAULT_RESOURCE_PROFILE,
        help_heading = "Source limits",
        hide_short_help = true
    )]
    pub(crate) profile: ResourceProfile,

    /// Override source bytes as max_source_bytes=POSITIVE_U64.
    #[arg(
        long = "resource-limit",
        value_name = "max_source_bytes=POSITIVE_U64",
        value_parser = parse_detect_resource_limit_override,
        help_heading = "Source limits",
        hide_short_help = true
    )]
    pub(crate) limits: Vec<ResourceLimitOverride>,
}

impl From<DetectResourceCliArgs> for ResourceCliArgs {
    fn from(value: DetectResourceCliArgs) -> Self {
        Self {
            profile: value.profile,
            limits: value.limits,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResourceLimitOverride {
    pub(crate) stable_id: String,
    pub(crate) value: u64,
}

#[cfg(feature = "shell-completions")]
#[derive(Debug, ClapArgs)]
pub(crate) struct CompletionArgs {
    /// Shell to generate completions for.
    #[arg(value_enum)]
    pub(crate) shell: clap_complete::aot::Shell,
}

#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct ParseCliArgs {
    /// Mermaid theme override.
    #[arg(
        short = 't',
        long,
        value_parser = theme_value_parser(),
        help_heading = "Mermaid configuration"
    )]
    pub(crate) theme: Option<String>,

    /// Input compatibility policy (`mermaid-12` or `mermaid-13`).
    #[arg(
        long,
        value_name = "POLICY",
        value_parser = merman::CompatibilityPolicy::parse,
        help_heading = "Mermaid configuration",
        hide_short_help = true
    )]
    pub(crate) compat: Option<merman::CompatibilityPolicy>,

    #[command(flatten)]
    pub(crate) source: SourceCliArgs,
}

#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct SourceCliArgs {
    /// Emit an error diagram instead of failing on parse errors.
    #[arg(
        long = "suppress-errors",
        help_heading = "Mermaid configuration",
        hide_short_help = true
    )]
    pub(crate) suppress_errors: bool,

    /// JSON Mermaid configuration file.
    #[arg(
        short = 'c',
        long = "config-file",
        value_hint = ValueHint::FilePath,
        help_heading = "Mermaid configuration"
    )]
    pub(crate) config_file: Option<PathBuf>,

    #[command(flatten)]
    pub(crate) runtime: RuntimeCliArgs,
}

#[derive(Debug, Clone, PartialEq, Eq, ClapArgs, Default)]
pub(crate) struct RuntimeCliArgs {
    /// Runtime source for clock, local timezone, and operation randomness.
    #[arg(
        long = "runtime",
        value_enum,
        default_value_t = RuntimePolicyKind::Deterministic,
        help_heading = "Runtime policy",
        hide_short_help = true
    )]
    pub(crate) policy: RuntimePolicyKind,

    #[cfg(feature = "system-clock")]
    /// Use the system clock while keeping other runtime sources deterministic.
    #[arg(
        long = "system-clock",
        help_heading = "Runtime policy",
        hide_short_help = true
    )]
    pub(crate) system_clock: bool,

    #[cfg(feature = "system-timezone")]
    /// Use the system local timezone while keeping other runtime sources deterministic.
    #[arg(
        long = "system-timezone",
        help_heading = "Runtime policy",
        hide_short_help = true
    )]
    pub(crate) system_timezone: bool,

    #[cfg(feature = "system-random")]
    /// Use system randomness while keeping other runtime sources deterministic.
    #[arg(
        long = "system-random",
        help_heading = "Runtime policy",
        hide_short_help = true
    )]
    pub(crate) system_random: bool,

    #[cfg(feature = "system-timing")]
    /// Enable operation timing diagnostics through the compiled system timing adapter.
    #[arg(
        long = "system-timing",
        help_heading = "Runtime policy",
        hide_short_help = true
    )]
    pub(crate) system_timing: bool,

    /// Override the local "today" date for time-dependent diagrams.
    #[arg(
        long = "fixed-today",
        value_parser = parse_civil_date,
        help_heading = "Runtime policy",
        hide_short_help = true
    )]
    pub(crate) fixed_today: Option<CivilDate>,

    #[arg(
        long = "fixed-unix-millis",
        value_parser = parse_fixed_unix_millis,
        allow_hyphen_values = true,
        conflicts_with = "fixed_today",
        help = "Override the clock with exact Unix milliseconds within the JavaScript Date range.",
        help_heading = "Runtime policy",
        hide_short_help = true
    )]
    pub(crate) fixed_unix_millis: Option<i64>,

    /// Override the local timezone offset in minutes for time-dependent diagrams.
    #[arg(
        long = "fixed-local-offset-minutes",
        value_parser = parse_fixed_local_offset_minutes,
        allow_hyphen_values = true,
        help_heading = "Runtime policy",
        hide_short_help = true
    )]
    pub(crate) fixed_local_offset_minutes: Option<i32>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum RuntimePolicyKind {
    #[default]
    Deterministic,
    #[cfg(all(
        feature = "system-clock",
        feature = "system-timezone",
        feature = "system-random"
    ))]
    Native,
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[derive(Debug, Clone, Default, ClapArgs)]
pub(crate) struct NativeThemeCliArgs {
    /// Merman preset ID, v2 JSON file (`-` for stdin), or Mermaid theme ID.
    #[arg(
        short = 't',
        long,
        value_name = "ID_OR_PATH",
        value_hint = ValueHint::FilePath,
        value_parser = clap::builder::PathBufValueParser::new().map(crate::theme::ThemeInput::parse),
        help_heading = "Theme"
    )]
    pub(crate) theme: Option<crate::theme::ThemeInput>,

    /// Appearance for a native preset or document. Defaults to the selected theme's default.
    #[arg(long, value_parser = appearance_value_parser(), help_heading = "Theme")]
    pub(crate) appearance: Option<Appearance>,

    /// Decide whether the CLI selection or a source-authored Mermaid theme takes precedence.
    #[arg(long, value_parser = theme_precedence_value_parser(), default_value = "host", help_heading = "Theme")]
    pub(crate) theme_precedence: ThemePrecedence,

    /// Paint the diagram canvas with a color or use `transparent`. Native SVG paints
    /// an opaque background as a rectangle behind the diagram.
    #[cfg(feature = "svg")]
    #[arg(short = 'b', long, value_name = "COLOR", value_parser = crate::theme::parse_background, help_heading = "Theme")]
    pub(crate) background: Option<Color>,
}
