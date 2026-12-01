use clap::builder::{PossibleValue, PossibleValuesParser, TypedValueParser};
use clap::{Args as ClapArgs, Parser, Subcommand, ValueEnum, ValueHint};
use merman::model::time::{CivilDate, UtcOffset};
#[cfg(any(feature = "svg", feature = "ascii"))]
use merman::theme::{Appearance, ThemePrecedence};
#[cfg(feature = "svg")]
use merman::theme::{BuiltinPreset, Color};
#[cfg(feature = "analysis")]
use merman_analysis::{AnalysisRuleProfile, DiagnosticSeverity, configurable_rule_descriptor};
use std::path::PathBuf;
use std::str::FromStr;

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
    #[cfg(feature = "svg")]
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

#[cfg(feature = "svg")]
#[derive(Debug, ClapArgs)]
pub(crate) struct ThemeArgs {
    #[command(subcommand)]
    pub(crate) command: ThemeCommand,
}

#[cfg(feature = "svg")]
#[derive(Debug, Subcommand)]
pub(crate) enum ThemeCommand {
    /// List native presets and their default-appearance swatches.
    List {
        /// Print the shared theme catalog as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Export an editable v2 document for a native preset.
    Export(ThemeExportArgs),
    /// Validate a v2 document and show its contrast results.
    Check(ThemeCheckArgs),
}

#[cfg(feature = "svg")]
#[derive(Debug, ClapArgs)]
pub(crate) struct ThemeExportArgs {
    /// Built-in Merman preset to export.
    #[arg(value_name = "PRESET_ID", value_parser = builtin_preset_value_parser())]
    pub(crate) preset: BuiltinPreset,

    /// Export a small template that extends the preset.
    #[arg(long)]
    pub(crate) minimal: bool,

    /// Output file. Defaults to stdout.
    #[arg(short, long, value_name = "FILE", value_hint = ValueHint::FilePath)]
    pub(crate) output: Option<PathBuf>,
}

#[cfg(feature = "svg")]
#[derive(Debug, ClapArgs)]
pub(crate) struct ThemeCheckArgs {
    /// Theme document JSON file. Omit it when piping stdin, or use `-` to read stdin explicitly.
    #[arg(value_name = "FILE", value_hint = ValueHint::FilePath)]
    pub(crate) input: Option<PathBuf>,

    /// Check this appearance. Defaults to the document's default appearance.
    #[arg(long, value_parser = appearance_value_parser())]
    pub(crate) appearance: Option<Appearance>,

    /// Fail when any checked contrast pair misses its target.
    #[arg(long)]
    pub(crate) strict_contrast: bool,

    /// Print the resolved theme, contrast ratios, and diagnostics as JSON.
    #[arg(long)]
    pub(crate) json: bool,

    #[command(flatten)]
    pub(crate) operation: OperationCliArgs,
}

#[cfg(feature = "rustdoc")]
#[derive(Debug, ClapArgs)]
pub(crate) struct RustdocArgs {
    #[command(subcommand)]
    pub(crate) command: RustdocCommand,
}

#[cfg(feature = "rustdoc")]
#[derive(Debug, Subcommand)]
pub(crate) enum RustdocCommand {
    /// Build the complete managed Rustdoc fragment bundle.
    Build(RustdocCommandArgs),
    /// Check the managed Rustdoc fragment bundle without writing.
    Check(RustdocCommandArgs),
}

#[cfg(feature = "rustdoc")]
#[derive(Debug, ClapArgs)]
pub(crate) struct RustdocCommandArgs {
    /// Rustdoc fragment configuration file.
    #[arg(
        short,
        long,
        value_name = "PATH",
        value_hint = ValueHint::FilePath,
        default_value = "merman-rustdoc.toml"
    )]
    pub(crate) config: PathBuf,

    /// Suppress non-error progress output.
    #[arg(short, long)]
    pub(crate) quiet: bool,

    #[command(flatten)]
    pub(crate) operation: OperationCliArgs,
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

#[derive(Debug, ClapArgs)]
pub(crate) struct DetectArgs {
    /// Input Mermaid file. Use `-` for stdin.
    #[arg(value_name = "INPUT", value_hint = ValueHint::FilePath)]
    pub(crate) input: Option<PathBuf>,

    #[command(flatten)]
    pub(crate) resources: DetectResourceCliArgs,
}

#[derive(Debug, ClapArgs)]
pub(crate) struct ParseArgs {
    /// Input Mermaid file. Use `-` for stdin.
    #[arg(value_name = "INPUT", value_hint = ValueHint::FilePath)]
    pub(crate) input: Option<PathBuf>,

    /// Pretty-print JSON output.
    #[arg(long)]
    pub(crate) pretty: bool,

    /// Include parse metadata alongside the model.
    #[arg(long, alias = "with-meta")]
    pub(crate) meta: bool,

    #[command(flatten)]
    pub(crate) parse: ParseCliArgs,

    #[command(flatten)]
    pub(crate) resources: ResourceCliArgs,
}

#[cfg(feature = "svg")]
#[derive(Debug, ClapArgs)]
pub(crate) struct LayoutArgs {
    /// Input Mermaid file. Use `-` for stdin.
    #[arg(value_name = "INPUT", value_hint = ValueHint::FilePath)]
    pub(crate) input: Option<PathBuf>,

    /// Pretty-print JSON output.
    #[arg(long)]
    pub(crate) pretty: bool,

    /// Include compatibility semantics, metadata, and the full effective configuration.
    #[arg(long)]
    pub(crate) snapshot: bool,

    #[command(flatten)]
    pub(crate) parse: ParseCliArgs,

    #[command(flatten)]
    pub(crate) render: LayoutRenderCliArgs,

    #[command(flatten)]
    pub(crate) resources: ResourceCliArgs,

    #[command(flatten)]
    pub(crate) operation: OperationCliArgs,
}

#[cfg(feature = "analysis")]
#[derive(Debug, ClapArgs)]
pub(crate) struct LintArgs {
    /// Input Mermaid or Markdown file. Use `-` for stdin.
    #[arg(value_name = "INPUT", value_hint = ValueHint::FilePath)]
    pub(crate) input: Option<PathBuf>,

    /// Optional file name to use when linting stdin.
    #[arg(
        long = "stdin-file-name",
        value_hint = ValueHint::FilePath,
        help_heading = "Input handling"
    )]
    pub(crate) stdin_file_name: Option<PathBuf>,

    /// Output format for diagnostics.
    #[arg(
        long,
        value_enum,
        default_value_t = LintOutputFormat::Text,
        help_heading = "Output"
    )]
    pub(crate) format: LintOutputFormat,

    /// Pretty-print JSON output.
    #[arg(long)]
    pub(crate) pretty: bool,

    #[command(flatten)]
    pub(crate) analysis: AnalysisCliArgs,

    #[command(flatten)]
    pub(crate) resources: ResourceCliArgs,
}

#[cfg(feature = "fixes")]
#[derive(Debug, ClapArgs)]
pub(crate) struct FixArgs {
    /// Input Mermaid or Markdown file. Use `-` for stdin.
    #[arg(value_name = "INPUT", value_hint = ValueHint::FilePath)]
    pub(crate) input: Option<PathBuf>,

    /// Optional file name to use when fixing stdin.
    #[arg(
        long = "stdin-file-name",
        value_hint = ValueHint::FilePath,
        help_heading = "Input handling"
    )]
    pub(crate) stdin_file_name: Option<PathBuf>,

    /// Exit 1 when the selected fixes would change the source.
    #[arg(
        long,
        conflicts_with_all = ["diff", "write", "output"],
        help_heading = "Output"
    )]
    pub(crate) check: bool,

    /// Print a unified diff and exit 1 when the source would change.
    #[arg(
        long,
        conflicts_with_all = ["check", "write", "output"],
        help_heading = "Output"
    )]
    pub(crate) diff: bool,

    /// Write the result back to the input file.
    #[arg(
        long,
        conflicts_with_all = ["check", "diff", "output"],
        help_heading = "Output"
    )]
    pub(crate) write: bool,

    /// Write the result to this file instead of stdout.
    #[arg(
        short = 'o',
        long,
        conflicts_with_all = ["check", "diff", "write"],
        value_hint = ValueHint::FilePath,
        help_heading = "Output"
    )]
    pub(crate) output: Option<PathBuf>,

    /// Restrict fixes to this fixable lint rule id. Can be repeated.
    #[arg(
        long = "rule",
        value_name = "RULE_ID",
        value_parser = parse_fix_rule_id,
        help_heading = "Fix selection"
    )]
    pub(crate) rules: Vec<String>,

    /// Select an exact stable fix id. Can be repeated.
    #[arg(
        long = "fix",
        value_name = "STABLE_FIX_ID",
        value_parser = parse_fix_id,
        help_heading = "Fix selection"
    )]
    pub(crate) fixes: Vec<merman_analysis::FixId>,

    /// Suppress non-error fix selection diagnostics.
    #[arg(short = 'q', long, help_heading = "Output")]
    pub(crate) quiet: bool,

    #[command(flatten)]
    pub(crate) analysis: AnalysisCliArgs,

    #[command(flatten)]
    pub(crate) resources: ResourceCliArgs,
}

#[cfg(feature = "analysis")]
#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct AnalysisCliArgs {
    /// Include Markdown fence diagnostics by scanning `.md`, `.markdown`, or `.mdx` input.
    #[arg(long = "markdown", help_heading = "Analysis options")]
    pub(crate) markdown: bool,

    /// JSON Mermaid configuration file.
    #[arg(
        short = 'c',
        long = "config-file",
        value_hint = ValueHint::FilePath,
        help_heading = "Mermaid configuration",
        hide_short_help = true
    )]
    pub(crate) config_file: Option<PathBuf>,

    #[command(flatten)]
    pub(crate) runtime: RuntimeCliArgs,

    /// Built-in lint rule profile: core, recommended, or strict.
    #[arg(
        long = "lint-profile",
        value_name = "PROFILE",
        value_parser = parse_lint_profile,
        help_heading = "Lint rules",
        hide_short_help = true
    )]
    pub(crate) lint_profile: Option<AnalysisRuleProfile>,

    /// Enable a configurable lint rule by stable rule id. Can be repeated.
    #[arg(
        long = "enable-rule",
        value_name = "RULE_ID",
        value_parser = parse_lint_rule_id,
        help_heading = "Lint rules",
        hide_short_help = true
    )]
    pub(crate) enable_rules: Vec<String>,

    /// Disable a configurable lint rule by stable rule id. Can be repeated.
    #[arg(
        long = "disable-rule",
        value_name = "RULE_ID",
        value_parser = parse_lint_rule_id,
        help_heading = "Lint rules",
        hide_short_help = true
    )]
    pub(crate) disable_rules: Vec<String>,

    /// Override a configurable lint rule severity as RULE_ID=error|warning|info|hint. Can be repeated.
    #[arg(
        long = "rule-severity",
        value_name = "RULE_ID=SEVERITY",
        value_parser = parse_lint_rule_severity_override,
        help_heading = "Lint rules",
        hide_short_help = true
    )]
    pub(crate) rule_severities: Vec<LintRuleSeverityOverride>,
}

#[cfg(feature = "analysis")]
#[derive(Debug, ClapArgs)]
pub(crate) struct LintRulesArgs {
    /// Output format for rule metadata.
    #[arg(
        long,
        value_enum,
        default_value_t = LintOutputFormat::Json,
        help_heading = "Output"
    )]
    pub(crate) format: LintOutputFormat,

    /// Pretty-print JSON output.
    #[arg(long)]
    pub(crate) pretty: bool,

    /// Only list rules that public lint configuration can reference.
    #[arg(long = "configurable", help_heading = "Rule filters")]
    pub(crate) configurable: bool,
}

#[cfg(feature = "analysis")]
#[derive(Debug, Clone, Copy, Default, ValueEnum)]
pub(crate) enum LintOutputFormat {
    Json,
    #[default]
    Text,
}

#[cfg(feature = "analysis")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LintRuleSeverityOverride {
    pub(crate) rule_id: String,
    pub(crate) severity: DiagnosticSeverity,
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[derive(Debug, ClapArgs)]
pub(crate) struct RenderArgs {
    /// Input Mermaid file. Use `-` for stdin.
    #[arg(value_name = "INPUT", value_hint = ValueHint::FilePath)]
    pub(crate) input: Option<PathBuf>,

    /// Output file. Use `-` for stdout.
    #[arg(
        short = 'o',
        long,
        value_name = "OUTPUT",
        value_hint = ValueHint::FilePath,
        help_heading = "Render input and output"
    )]
    pub(crate) output: Option<PathBuf>,

    /// Fit Shoal or Kanban placement toward --width in CSS pixels when supported (experimental).
    #[cfg(all(
        feature = "svg",
        any(feature = "layout-shoal", feature = "diagram-kanban")
    ))]
    #[arg(long, requires = "container_width", help_heading = "Layout viewport")]
    pub(crate) fit_width: bool,

    /// Replay an optional Shoal preview layout frame from a JSON file.
    #[cfg(feature = "layout-shoal")]
    #[arg(long, value_name = "PATH", value_hint = ValueHint::FilePath, help_heading = "Render input and output")]
    pub(crate) preview_frame_in: Option<PathBuf>,

    /// Write a captured Shoal preview layout frame to a new JSON file when available.
    #[cfg(feature = "layout-shoal")]
    #[arg(long, value_name = "PATH", value_hint = ValueHint::FilePath, help_heading = "Render input and output")]
    pub(crate) preview_frame_out: Option<PathBuf>,

    /// Interpret the input as Mermaid source or an existing SVG document.
    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    #[arg(
        long = "input-kind",
        value_enum,
        help_heading = "Render input and output",
        hide_short_help = true
    )]
    pub(crate) input_kind: Option<RenderInputKind>,

    #[command(flatten)]
    pub(crate) options: NativeRenderOptions,

    #[command(flatten)]
    pub(crate) resources: ResourceCliArgs,

    #[command(flatten)]
    pub(crate) operation: OperationCliArgs,
}

#[cfg(feature = "markdown")]
#[derive(Debug, ClapArgs)]
pub(crate) struct BatchArgs {
    /// Input Markdown file. Use `-` for stdin.
    #[arg(value_name = "INPUT", value_hint = ValueHint::FilePath)]
    pub(crate) input: Option<PathBuf>,

    /// Logical source file name for Markdown read from stdin.
    #[arg(
        long = "stdin-file-name",
        value_hint = ValueHint::FilePath,
        help_heading = "Batch input and output"
    )]
    pub(crate) stdin_file_name: Option<PathBuf>,

    /// Tool-owned directory for the rewritten document and generated artifacts.
    #[arg(
        short = 'o',
        long = "output-dir",
        value_hint = ValueHint::DirPath,
        help_heading = "Batch input and output"
    )]
    pub(crate) output_dir: Option<PathBuf>,

    #[cfg(feature = "parallel-markdown")]
    /// Maximum number of Markdown charts rendered concurrently.
    #[arg(
        short = 'j',
        long = "jobs",
        value_parser = parse_positive_usize,
        help_heading = "Batch input and output"
    )]
    pub(crate) jobs: Option<usize>,

    #[command(flatten)]
    pub(crate) options: BatchRenderOptions,

    #[command(flatten)]
    pub(crate) resources: ResourceCliArgs,

    #[command(flatten)]
    pub(crate) operation: OperationCliArgs,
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
        help_heading = "Mermaid configuration",
        hide_short_help = true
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

    /// Override the diagram canvas with a color or `transparent`.
    #[cfg(feature = "svg")]
    #[arg(short = 'b', long, value_name = "COLOR", value_parser = crate::theme::parse_background, help_heading = "Theme")]
    pub(crate) background: Option<Color>,
}

#[cfg(feature = "svg")]
#[derive(Debug, Clone, Default, ClapArgs)]
pub(crate) struct RenderCliArgs {
    #[cfg(feature = "native-fonts")]
    #[command(flatten)]
    pub(crate) fonts: FontCliArgs,

    #[cfg(feature = "svg")]
    /// Math renderer override. Unspecified uses the compiled default; `ratex` requires `math`.
    #[arg(
        long = "math-renderer",
        value_enum,
        help_heading = "Merman renderer controls",
        hide_short_help = true
    )]
    pub(crate) math_renderer: Option<MathRendererKind>,

    #[cfg(feature = "svg")]
    /// Available container width for size-sensitive layouts.
    #[arg(
        short = 'w',
        long = "width",
        value_parser = parse_positive_f64,
        help_heading = "Layout viewport",
        hide_short_help = true
    )]
    pub(crate) container_width: Option<f64>,

    #[cfg(feature = "svg")]
    /// Available container height for size-sensitive layouts.
    #[arg(
        short = 'H',
        long = "height",
        value_parser = parse_positive_f64,
        help_heading = "Layout viewport",
        hide_short_help = true
    )]
    pub(crate) container_height: Option<f64>,

    #[cfg(feature = "svg")]
    /// Root SVG id and internal marker prefix.
    #[arg(
        short = 'I',
        long = "svg-id",
        help_heading = "SVG output",
        hide_short_help = true
    )]
    pub(crate) svg_id: Option<String>,

    #[cfg(feature = "svg")]
    /// Stabilize rough/hand-drawn rendering where supported.
    #[arg(
        long = "hand-drawn-seed",
        help_heading = "Deterministic rendering",
        hide_short_help = true
    )]
    pub(crate) hand_drawn_seed: Option<u64>,
}

#[cfg(feature = "svg")]
#[derive(Debug, Clone, ClapArgs)]
pub(crate) struct LayoutRenderCliArgs {
    /// Math renderer override. Unspecified uses the compiled default; `ratex` requires `math`.
    #[arg(long = "math-renderer", value_enum, help_heading = "Layout controls")]
    pub(crate) math_renderer: Option<MathRendererKind>,

    /// Available container width for size-sensitive layouts.
    #[arg(
        short = 'w',
        long = "width",
        value_parser = parse_positive_f64,
        help_heading = "Layout viewport"
    )]
    pub(crate) container_width: Option<f64>,

    /// Available container height for size-sensitive layouts.
    #[arg(
        short = 'H',
        long = "height",
        value_parser = parse_positive_f64,
        help_heading = "Layout viewport"
    )]
    pub(crate) container_height: Option<f64>,
}

#[cfg(feature = "native-fonts")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum FontMeasurementKind {
    Deterministic,
    Native,
}

#[cfg(feature = "native-fonts")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum FontSystemKind {
    Off,
    /// Enable the build's default system font provider.
    On,
    /// Use Merman's bounded system font discovery.
    #[cfg(feature = "platform-system-font-query")]
    Bounded,
    /// Query the platform's font catalog. Platform metadata access is outside Merman's scan limits.
    #[cfg(feature = "platform-system-font-query")]
    Platform,
}

#[cfg(feature = "native-fonts")]
impl FontSystemKind {
    pub(crate) const fn platform_is_default() -> bool {
        cfg!(any(
            feature = "platform-system-font-default",
            all(windows, feature = "windows-platform-font-default")
        ))
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On => "on",
            #[cfg(feature = "platform-system-font-query")]
            Self::Bounded => "bounded",
            #[cfg(feature = "platform-system-font-query")]
            Self::Platform => "platform",
        }
    }

    #[cfg(feature = "platform-system-font-query")]
    pub(crate) fn platform_selected(selection: Option<Self>) -> bool {
        match selection {
            Some(Self::Bounded | Self::Off) => false,
            Some(Self::Platform) => true,
            Some(Self::On) | None => Self::platform_is_default(),
        }
    }
}

#[cfg(feature = "native-fonts")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FontSource {
    File(PathBuf),
    Directory(PathBuf),
}

#[cfg(feature = "native-fonts")]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FontCliArgs {
    pub(crate) sources: Vec<FontSource>,
    pub(crate) measurement: Option<FontMeasurementKind>,
    pub(crate) system: Option<FontSystemKind>,
    pub(crate) max_bytes: Option<usize>,
    pub(crate) max_measurements: Option<usize>,
}

#[cfg(feature = "native-fonts")]
#[derive(ClapArgs)]
struct FontArgumentDefinitions {
    /// Load a local font file and enable native Mermaid text measurement; repeatable, earlier sources take precedence.
    #[arg(long = "font-file", value_name = "PATH", value_hint = ValueHint::FilePath, help_heading = "Native fonts")]
    font_file: Vec<PathBuf>,
    /// Load fonts from a bounded directory scan and enable native Mermaid text measurement; repeatable.
    #[arg(long = "font-dir", value_name = "PATH", value_hint = ValueHint::DirPath, help_heading = "Native fonts")]
    font_dir: Vec<PathBuf>,
    /// Text measurement: SVG defaults to deterministic; PNG/JPEG/PDF use native fonts for shared layout and painting. Explicit deterministic keeps approximate layout.
    #[arg(long = "font-measurement", value_enum, help_heading = "Native fonts")]
    font_measurement: Option<FontMeasurementKind>,
    /// Control system font discovery; native encoded output enables it by default. Explicit font sources stay closed unless on is selected.
    #[cfg_attr(
        feature = "platform-system-font-query",
        arg(help = concat!(
            "Control system font discovery. Native encoded output enables it by default. ",
            "The values on, bounded, and platform enable system fallback for explicit fonts."
        ))
    )]
    #[arg(long = "font-system", value_enum, help_heading = "Native fonts")]
    font_system: Option<FontSystemKind>,
    /// Byte budget for the entire native font context, including explicit and selected system fonts
    /// (default 256 MiB, or 384 MiB on macOS with system fonts and a trusted input profile).
    /// Use a positive integer in bytes or with a KiB, MiB, or GiB suffix, such as 256MiB.
    #[arg(
        long = "font-max-bytes",
        value_name = "SIZE",
        value_parser = parse_font_max_bytes,
        value_hint = ValueHint::Other,
        help_heading = "Native fonts"
    )]
    font_max_bytes: Option<usize>,
    /// Maximum uncached native font shaping probes per diagram (default: 16384); independent of --resource-profile.
    #[arg(
        long = "font-max-measurements",
        value_name = "COUNT",
        value_hint = ValueHint::Other,
        help_heading = "Native fonts"
    )]
    font_max_measurements: Option<usize>,
}

#[cfg(feature = "native-fonts")]
impl clap::Args for FontCliArgs {
    fn augment_args(command: clap::Command) -> clap::Command {
        FontArgumentDefinitions::augment_args(command)
    }

    fn augment_args_for_update(command: clap::Command) -> clap::Command {
        FontArgumentDefinitions::augment_args_for_update(command)
    }
}

#[cfg(feature = "native-fonts")]
impl clap::FromArgMatches for FontCliArgs {
    fn from_arg_matches(matches: &clap::ArgMatches) -> Result<Self, clap::Error> {
        let mut sources = Vec::new();
        for (name, directory) in [("font_file", false), ("font_dir", true)] {
            if let (Some(indices), Some(paths)) =
                (matches.indices_of(name), matches.get_many::<PathBuf>(name))
            {
                sources.extend(indices.zip(paths).map(|(index, path)| {
                    (
                        index,
                        if directory {
                            FontSource::Directory(path.clone())
                        } else {
                            FontSource::File(path.clone())
                        },
                    )
                }));
            }
        }
        sources.sort_by_key(|(index, _)| *index);
        Ok(Self {
            sources: sources.into_iter().map(|(_, source)| source).collect(),
            measurement: matches
                .get_one::<FontMeasurementKind>("font_measurement")
                .copied(),
            system: matches.get_one::<FontSystemKind>("font_system").copied(),
            max_bytes: matches.get_one::<usize>("font_max_bytes").copied(),
            max_measurements: matches.get_one::<usize>("font_max_measurements").copied(),
        })
    }

    fn update_from_arg_matches(&mut self, matches: &clap::ArgMatches) -> Result<(), clap::Error> {
        *self = Self::from_arg_matches(matches)?;
        Ok(())
    }
}

#[cfg(feature = "svg")]
impl LayoutRenderCliArgs {
    pub(crate) fn into_render_args(self) -> RenderCliArgs {
        RenderCliArgs {
            math_renderer: self.math_renderer,
            container_width: self.container_width,
            container_height: self.container_height,
            svg_id: None,
            hand_drawn_seed: None,
            #[cfg(feature = "native-fonts")]
            fonts: FontCliArgs::default(),
        }
    }
}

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

#[cfg(any(feature = "svg", feature = "ascii"))]
#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct NativeRenderOptions {
    /// Output format. Defaults to the first compiled output format.
    #[arg(
        short = 'f',
        long = "format",
        value_enum,
        help_heading = "Render input and output"
    )]
    pub(crate) format: Option<RenderFormat>,

    #[command(flatten)]
    pub(crate) graphical: GraphicalRenderCliArgs,

    #[cfg(feature = "ascii")]
    #[command(flatten)]
    pub(crate) text: Option<TextOutputCliArgs>,
}

#[cfg(feature = "markdown")]
#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct BatchRenderOptions {
    /// Output format. Defaults to SVG.
    #[arg(
        short = 'f',
        long = "format",
        value_enum,
        help_heading = "Batch output"
    )]
    pub(crate) format: Option<BatchRenderFormat>,

    #[command(flatten)]
    pub(crate) graphical: GraphicalRenderCliArgs,
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct GraphicalRenderCliArgs {
    #[cfg(feature = "svg")]
    /// SVG consumer: parity (default), static for fixed markup, or resvg-safe for resvg/usvg.
    ///
    /// Readable only adds text fallbacks for consumers that ignore HTML labels and can show
    /// duplicate text in browsers. PNG/JPEG/PDF use static generation and resvg-safe conversion.
    #[arg(
        long = "svg-pipeline",
        value_enum,
        help_heading = "Merman renderer controls",
        hide_short_help = true
    )]
    pub(crate) svg_pipeline: Option<SvgPipelineKind>,

    #[cfg(feature = "svg")]
    /// CSS file injected into SVG output before export.
    #[arg(
        short = 'C',
        long = "css-file",
        value_hint = ValueHint::FilePath,
        help_heading = "Mermaid configuration",
        hide_short_help = true
    )]
    pub(crate) css_file: Option<PathBuf>,

    /// Suppress non-error log output.
    #[arg(short = 'q', long = "quiet", help_heading = "Render input and output")]
    pub(crate) quiet: bool,

    #[cfg(any(feature = "png", feature = "jpeg"))]
    #[command(flatten)]
    pub(crate) raster: RasterCliArgs,

    #[cfg(feature = "pdf")]
    #[command(flatten)]
    pub(crate) pdf: PdfCliArgs,

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    #[command(flatten)]
    pub(crate) embedded_images: EmbeddedImageCliArgs,

    #[cfg(feature = "icons")]
    #[command(flatten)]
    pub(crate) icons: NativeIconCliArgs,

    #[command(flatten)]
    pub(crate) parse: SourceCliArgs,

    #[command(flatten)]
    pub(crate) theme: NativeThemeCliArgs,

    #[cfg(feature = "svg")]
    #[command(flatten)]
    pub(crate) render: RenderCliArgs,
}

#[cfg(any(feature = "png", feature = "jpeg"))]
#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct RasterCliArgs {
    /// Raster output scale factor. Defaults to 1.
    #[arg(
        short = 's',
        long = "scale",
        value_parser = parse_positive_f32,
        help_heading = "Raster output",
        hide_short_help = true
    )]
    pub(crate) scale: Option<f32>,

    /// Fit raster output to this CSS-pixel width before applying --scale.
    #[arg(
        long = "raster-fit-width",
        value_parser = parse_positive_u32,
        help_heading = "Merman raster controls",
        hide_short_help = true
    )]
    pub(crate) raster_fit_width: Option<u32>,

    /// Fit raster output to this CSS-pixel height before applying --scale.
    #[arg(
        long = "raster-fit-height",
        value_parser = parse_positive_u32,
        help_heading = "Merman raster controls",
        hide_short_help = true
    )]
    pub(crate) raster_fit_height: Option<u32>,

    /// Maximum raster output width after scale and fit. Defaults to 4096.
    #[arg(
        long = "raster-max-width",
        value_parser = parse_positive_u32,
        help_heading = "Merman raster controls",
        hide_short_help = true
    )]
    pub(crate) raster_max_width: Option<u32>,

    /// Maximum raster output height after scale and fit. Defaults to 4096.
    #[arg(
        long = "raster-max-height",
        value_parser = parse_positive_u32,
        help_heading = "Merman raster controls",
        hide_short_help = true
    )]
    pub(crate) raster_max_height: Option<u32>,

    /// Maximum raster output pixels after scale and fit. Defaults to 4096*4096.
    #[arg(
        long = "raster-max-pixels",
        value_parser = parse_positive_u64,
        help_heading = "Merman raster controls",
        hide_short_help = true
    )]
    pub(crate) raster_max_pixels: Option<u64>,

    /// Disable raster size limits. Use only for trusted oversized exports.
    #[arg(
        long = "raster-unbounded",
        conflicts_with_all = ["raster_max_width", "raster_max_height", "raster_max_pixels"],
        help_heading = "Merman raster controls",
        hide_short_help = true
    )]
    pub(crate) raster_unbounded: bool,
}

#[cfg(feature = "pdf")]
#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct PdfCliArgs {
    /// Sampling scale for SVG filters that require localized PDF bitmaps. Defaults to 4.
    #[arg(
        long = "pdf-filter-scale",
        value_parser = parse_positive_f32,
        help_heading = "Merman PDF controls",
        hide_short_help = true
    )]
    pub(crate) filter_scale: Option<f32>,

    /// Maximum aggregate pixels retained as localized PDF filter images. Defaults to 33554432.
    #[arg(
        long = "pdf-max-filter-image-pixels",
        visible_alias = "pdf-max-filter-pixels",
        value_parser = parse_positive_u64,
        conflicts_with = "filter_images_unbounded",
        help_heading = "Merman PDF controls",
        hide_short_help = true
    )]
    pub(crate) max_filter_image_pixels: Option<u64>,

    /// Disable the retained PDF filter-image pixel budget for trusted inputs.
    #[arg(
        long = "pdf-filter-images-unbounded",
        visible_alias = "pdf-filter-unbounded",
        conflicts_with = "max_filter_image_pixels",
        help_heading = "Merman PDF controls",
        hide_short_help = true
    )]
    pub(crate) filter_images_unbounded: bool,
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct EmbeddedImageCliArgs {
    /// Maximum decoded data-URL bytes for one embedded image. Defaults to 16777216.
    #[arg(
        long = "embedded-image-max-bytes",
        value_parser = parse_positive_u64,
        conflicts_with = "embedded_images_unbounded",
        help_heading = "Merman embedded-image controls",
        hide_short_help = true
    )]
    pub(crate) max_image_bytes: Option<u64>,

    /// Maximum aggregate decoded data-URL bytes for embedded images. Defaults to 33554432.
    #[arg(
        long = "embedded-image-max-total-bytes",
        value_parser = parse_positive_u64,
        conflicts_with = "embedded_images_unbounded",
        help_heading = "Merman embedded-image controls",
        hide_short_help = true
    )]
    pub(crate) max_total_bytes: Option<u64>,

    /// Maximum intrinsic pixels for one embedded raster image. Defaults to 16777216.
    #[arg(
        long = "embedded-image-max-pixels",
        value_parser = parse_positive_u64,
        conflicts_with = "embedded_images_unbounded",
        help_heading = "Merman embedded-image controls",
        hide_short_help = true
    )]
    pub(crate) max_image_pixels: Option<u64>,

    /// Maximum aggregate intrinsic pixels for embedded raster images. Defaults to 33554432.
    #[arg(
        long = "embedded-image-max-total-pixels",
        value_parser = parse_positive_u64,
        conflicts_with = "embedded_images_unbounded",
        help_heading = "Merman embedded-image controls",
        hide_short_help = true
    )]
    pub(crate) max_total_pixels: Option<u64>,

    /// Disable embedded raster image decode budgets for trusted inputs.
    #[arg(
        long = "embedded-images-unbounded",
        conflicts_with_all = [
            "max_image_bytes",
            "max_total_bytes",
            "max_image_pixels",
            "max_total_pixels"
        ],
        help_heading = "Merman embedded-image controls",
        hide_short_help = true
    )]
    pub(crate) embedded_images_unbounded: bool,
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

#[cfg(feature = "icons")]
#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct NativeIconCliArgs {
    #[cfg(feature = "network-icons")]
    /// Allow icon pack loading from public HTTP(S) destinations.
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

    /// Iconify package name or local package path. Can be repeated.
    #[arg(
        long = "icon-pack",
        value_name = "PACKAGE_OR_PATH",
        action = clap::ArgAction::Append,
        help_heading = "Icon packs",
        hide_short_help = true
    )]
    pub(crate) icon_packs: Vec<String>,

    /// Iconify prefix and source as PREFIX#SOURCE. Can be repeated.
    #[arg(
        long = "icon-pack-source",
        value_name = "PREFIX#SOURCE",
        action = clap::ArgAction::Append,
        help_heading = "Icon packs",
        hide_short_help = true
    )]
    pub(crate) icon_packs_names_and_urls: Vec<String>,
}

#[cfg(feature = "ascii")]
#[derive(Debug, Clone, ClapArgs, Default)]
pub(crate) struct TextOutputCliArgs {
    /// Mirror sequence participants below lifelines for ASCII/Unicode output.
    #[arg(
        long = "sequence-mirror-actors",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) sequence_mirror_actors: bool,

    /// Override the text renderer character set.
    #[arg(
        long = "ascii-charset",
        value_enum,
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_charset: Option<TextCharset>,

    /// Display-width convention used for terminal text measurement.
    #[arg(
        long = "ascii-width-profile",
        value_enum,
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_width_profile: Option<TextWidthProfile>,

    /// Padding inside Flowchart, Swimlane, and State node frames on both axes (zero is allowed).
    #[arg(
        long = "ascii-node-padding",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_node_padding: Option<usize>,

    /// Horizontal node padding in columns; overrides --ascii-node-padding for this axis.
    #[arg(
        long = "ascii-node-padding-x",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_node_padding_x: Option<usize>,

    /// Vertical node padding in rows; overrides --ascii-node-padding for this axis.
    #[arg(
        long = "ascii-node-padding-y",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_node_padding_y: Option<usize>,

    /// Preferred graph column gap; required label, route, and group clearance can increase it.
    #[arg(
        long = "ascii-graph-padding-x",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_graph_padding_x: Option<usize>,

    /// Preferred graph row gap; required label, route, and group clearance can increase it.
    #[arg(
        long = "ascii-graph-padding-y",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_graph_padding_y: Option<usize>,

    /// Flowchart node-label wrap width in terminal display cells.
    #[arg(
        long = "ascii-flowchart-node-label-wrap-width",
        value_parser = parse_positive_usize,
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_flowchart_wrap_width: Option<usize>,

    /// Override the default graph direction when Mermaid input omits one.
    #[arg(
        long = "ascii-direction",
        value_enum,
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_direction: Option<TextDirection>,

    /// Color mode for terminal text output.
    #[arg(
        long = "ascii-color",
        value_enum,
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_color: Option<TextColorMode>,

    /// XYChart vertical plot height for text output.
    #[arg(
        long = "xychart-vertical-plot-height",
        value_parser = parse_positive_usize,
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) xychart_vertical_plot_height: Option<usize>,

    /// XYChart category band width for text output.
    #[arg(
        long = "xychart-category-band-width",
        value_parser = parse_positive_usize,
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) xychart_category_band_width: Option<usize>,

    /// XYChart horizontal plot width for text output.
    #[arg(
        long = "xychart-horizontal-plot-width",
        value_parser = parse_positive_usize,
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) xychart_horizontal_plot_width: Option<usize>,

    /// Maximum graph grid cells for text route planning.
    #[arg(
        long = "ascii-max-grid-cells",
        value_parser = parse_positive_usize,
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_max_grid_cells: Option<usize>,

    /// Maximum terminal display-cell width for ASCII/Unicode output.
    #[arg(
        long = "ascii-max-width",
        value_parser = parse_positive_usize,
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_max_width: Option<usize>,

    /// Width overflow behavior for ASCII/Unicode output.
    #[arg(
        long = "ascii-overflow",
        value_enum,
        default_value = "allow",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_overflow: TextOverflowPolicy,

    /// Remove renderer-owned trailing spaces from emitted text rows.
    #[arg(
        long = "ascii-trim-trailing-spaces",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_trim_trailing_spaces: bool,

    /// Select canonical, compact, or automatic ASCII layout (auto requires --ascii-max-width).
    #[arg(
        long = "ascii-layout-profile",
        value_enum,
        default_value = "canonical",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_layout_profile: TextLayoutProfile,

    /// Permit a complete Plain graph document when bounded routing cannot draw the graph.
    #[arg(
        long = "ascii-graph-presentation",
        value_enum,
        default_value = "strict",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_graph_presentation: TextGraphPresentation,

    /// Use fixed node sizes and rank gaps for a flat Flowchart with strict presentation.
    #[arg(
        long = "ascii-graph-routing-space",
        value_enum,
        default_value = "expand",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_graph_routing_space: TextGraphRoutingSpace,

    /// Emit the canonical ASCII report JSON instead of text bytes.
    #[arg(
        long = "ascii-report",
        help_heading = "Text output",
        hide_short_help = true
    )]
    pub(crate) ascii_report: bool,
}

#[cfg(feature = "ascii")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum TextCharset {
    Ascii,
    Unicode,
}

#[cfg(feature = "ascii")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum TextWidthProfile {
    Unicode,
    Cjk,
}

#[cfg(feature = "ascii")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum TextDirection {
    LeftRight,
    TopDown,
}

#[cfg(feature = "ascii")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum TextOverflowPolicy {
    #[default]
    Allow,
    Fallback,
    Error,
}

#[cfg(feature = "ascii")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum TextLayoutProfile {
    #[default]
    Canonical,
    Compact,
    /// Try Compact once if Canonical exceeds the explicit width; then apply --ascii-overflow.
    Auto,
}

#[cfg(feature = "ascii")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum TextGraphPresentation {
    #[default]
    Strict,
    Adaptive,
}

#[cfg(feature = "ascii")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum TextGraphRoutingSpace {
    #[default]
    Expand,
    Fixed,
}

#[cfg(feature = "ascii")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum TextColorMode {
    Plain,
    Auto,
    Ansi16,
    Ansi256,
    Truecolor,
    Html,
}

#[cfg(feature = "svg")]
#[derive(Debug, Clone, Copy, Default, ValueEnum)]
pub(crate) enum MathRendererKind {
    #[default]
    None,
    #[cfg(feature = "math")]
    Ratex,
}

#[cfg(feature = "svg")]
#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum SvgPipelineKind {
    /// Default for browsers and Webviews; preserves Mermaid HTML labels and styles.
    Parity,
    /// Generates SVG for fixed markup, emitting only the container palette slots it uses.
    Static,
    /// Advanced text fallback for consumers that ignore HTML labels; browsers may show duplicates.
    Readable,
    /// Converts HTML labels and cleans SVG for resvg/usvg consumers.
    #[value(name = "resvg-safe", alias = "resvg_safe")]
    ResvgSafe,
}

pub(crate) type ResourceProfile = merman::model::resources::ResourceProfile;

fn resource_profile_value_parser() -> impl TypedValueParser<Value = ResourceProfile> {
    PossibleValuesParser::new(
        merman::model::resources::RESOURCE_PROFILE_DESCRIPTORS
            .iter()
            .map(|descriptor| PossibleValue::new(descriptor.id).help(descriptor.purpose)),
    )
    .map(|id| {
        ResourceProfile::from_id(&id).expect("possible values come from the resource descriptor")
    })
}

fn theme_value_parser() -> impl TypedValueParser<Value = String> {
    PossibleValuesParser::new(merman::supported_themes().iter().copied())
}

#[cfg(feature = "svg")]
fn builtin_preset_value_parser() -> impl TypedValueParser<Value = BuiltinPreset> {
    PossibleValuesParser::new(BuiltinPreset::ALL.iter().map(|preset| preset.as_str()))
        .map(|id| BuiltinPreset::from_id(&id).expect("listed built-in preset"))
}

#[cfg(any(feature = "svg", feature = "ascii"))]
fn appearance_value_parser() -> impl TypedValueParser<Value = Appearance> {
    PossibleValuesParser::new([Appearance::Light.as_str(), Appearance::Dark.as_str()]).map(
        |value| match value.as_str() {
            "light" => Appearance::Light,
            _ => Appearance::Dark,
        },
    )
}

#[cfg(any(feature = "svg", feature = "ascii"))]
fn theme_precedence_value_parser() -> impl TypedValueParser<Value = ThemePrecedence> {
    PossibleValuesParser::new(["host", "source"]).map(|value| match value.as_str() {
        "host" => ThemePrecedence::Host,
        _ => ThemePrecedence::Source,
    })
}

fn parse_resource_limit_override(value: &str) -> Result<ResourceLimitOverride, String> {
    let Some((stable_id, raw_value)) = value.split_once('=') else {
        return Err("expected STABLE_ID=POSITIVE_U64".to_string());
    };
    if stable_id.is_empty() || stable_id.trim() != stable_id {
        return Err(
            "resource limit id must be non-empty and contain no surrounding whitespace".to_string(),
        );
    }
    if raw_value.trim() != raw_value {
        return Err("resource limit value must contain no surrounding whitespace".to_string());
    }
    Ok(ResourceLimitOverride {
        stable_id: stable_id.to_string(),
        value: parse_positive_u64(raw_value)?,
    })
}

fn parse_detect_resource_limit_override(value: &str) -> Result<ResourceLimitOverride, String> {
    let resource_override = parse_resource_limit_override(value)?;
    if resource_override.stable_id
        != merman::model::resources::InputResourceLimitId::MaxSourceBytes.as_str()
    {
        return Err(
            "detect only accepts the `max_source_bytes` resource limit override".to_string(),
        );
    }
    Ok(resource_override)
}

#[cfg(any(feature = "svg", feature = "ascii"))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum RenderFormat {
    #[cfg(feature = "svg")]
    #[default]
    Svg,
    #[cfg(feature = "ascii")]
    #[cfg_attr(not(feature = "svg"), default)]
    Ascii,
    #[cfg(feature = "ascii")]
    Unicode,
    #[cfg(feature = "png")]
    Png,
    #[cfg(feature = "jpeg")]
    #[value(name = "jpg", alias = "jpeg")]
    Jpeg,
    #[cfg(feature = "pdf")]
    Pdf,
}

#[cfg(feature = "markdown")]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub(crate) enum BatchRenderFormat {
    #[default]
    Svg,
    #[cfg(feature = "png")]
    Png,
    #[cfg(feature = "jpeg")]
    #[value(name = "jpg", alias = "jpeg")]
    Jpeg,
    #[cfg(feature = "pdf")]
    Pdf,
}

#[cfg(feature = "markdown")]
impl From<BatchRenderFormat> for RenderFormat {
    fn from(format: BatchRenderFormat) -> Self {
        match format {
            BatchRenderFormat::Svg => Self::Svg,
            #[cfg(feature = "png")]
            BatchRenderFormat::Png => Self::Png,
            #[cfg(feature = "jpeg")]
            BatchRenderFormat::Jpeg => Self::Jpeg,
            #[cfg(feature = "pdf")]
            BatchRenderFormat::Pdf => Self::Pdf,
        }
    }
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

#[cfg(any(feature = "svg", feature = "ascii"))]
pub(crate) struct RenderFormatSpec {
    pub(crate) canonical: &'static str,
    pub(crate) feature: &'static str,
}

#[cfg(any(feature = "svg", feature = "ascii"))]
impl RenderFormatSpec {
    pub(crate) fn compiled(&self) -> Option<RenderFormat> {
        RenderFormat::from_str(self.canonical, false).ok()
    }
}

#[cfg(any(feature = "svg", feature = "ascii"))]
pub(crate) fn render_format_spec(value: &str) -> Option<RenderFormatSpec> {
    let (canonical, feature) = match value {
        "svg" => ("svg", "svg"),
        "ascii" | "txt" => ("ascii", "ascii"),
        "unicode" => ("unicode", "ascii"),
        "png" => ("png", "png"),
        "jpg" | "jpeg" => ("jpg", "jpeg"),
        "pdf" => ("pdf", "pdf"),
        _ => return None,
    };
    Some(RenderFormatSpec { canonical, feature })
}

#[cfg(feature = "svg")]
pub(crate) fn native_only_render_format(value: &str) -> Option<RenderFormatSpec> {
    render_format_spec(value).filter(|format| matches!(format.feature, "ascii" | "jpeg"))
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum RenderInputKind {
    Mermaid,
    Svg,
}

#[cfg(any(feature = "svg", feature = "ascii"))]
impl RenderFormat {
    pub(crate) fn extension(self) -> &'static str {
        match self {
            #[cfg(feature = "svg")]
            RenderFormat::Svg => "svg",
            #[cfg(feature = "ascii")]
            RenderFormat::Ascii | RenderFormat::Unicode => "txt",
            #[cfg(feature = "png")]
            RenderFormat::Png => "png",
            #[cfg(feature = "jpeg")]
            RenderFormat::Jpeg => "jpg",
            #[cfg(feature = "pdf")]
            RenderFormat::Pdf => "pdf",
        }
    }

    #[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
    pub(crate) fn requires_svg_encoding(self) -> bool {
        match self {
            #[cfg(feature = "png")]
            Self::Png => true,
            #[cfg(feature = "jpeg")]
            Self::Jpeg => true,
            #[cfg(feature = "pdf")]
            Self::Pdf => true,
            #[cfg(feature = "svg")]
            Self::Svg => false,
            #[cfg(feature = "ascii")]
            Self::Ascii | Self::Unicode => false,
        }
    }

    #[cfg(feature = "ascii")]
    pub(crate) fn is_text(self) -> bool {
        match self {
            Self::Ascii | Self::Unicode => true,
            #[cfg(feature = "svg")]
            Self::Svg => false,
            #[cfg(feature = "png")]
            Self::Png => false,
            #[cfg(feature = "jpeg")]
            Self::Jpeg => false,
            #[cfg(feature = "pdf")]
            Self::Pdf => false,
        }
    }
}

#[cfg(feature = "native-fonts")]
fn parse_font_max_bytes(value: &str) -> Result<usize, String> {
    let digits = value.bytes().take_while(u8::is_ascii_digit).count();
    let (amount, unit) = value.split_at(digits);
    let multiplier = match unit {
        "" => 1,
        "KiB" => 1 << 10,
        "MiB" => 1 << 20,
        "GiB" => 1 << 30,
        _ => return Err("expected a positive byte count or a size such as 256MiB".to_owned()),
    };
    parse_positive_usize(amount)?
        .checked_mul(multiplier)
        .ok_or_else(|| "font byte budget is too large for this platform".to_owned())
}

#[cfg(any(
    feature = "ascii",
    feature = "parallel-markdown",
    feature = "native-fonts"
))]
fn parse_positive_usize(value: &str) -> Result<usize, String> {
    let parsed = value
        .parse::<usize>()
        .map_err(|_| "expected a positive integer".to_string())?;
    if parsed == 0 {
        return Err("expected a positive integer".to_string());
    }
    Ok(parsed)
}

#[cfg(feature = "analysis")]
fn parse_lint_rule_severity_override(value: &str) -> Result<LintRuleSeverityOverride, String> {
    let Some((rule_id, severity)) = value.split_once('=') else {
        return Err("expected RULE_ID=SEVERITY".to_string());
    };
    if rule_id.trim().is_empty() {
        return Err("rule id must not be empty".to_string());
    }
    if configurable_rule_descriptor(rule_id).is_none() {
        return Err(format!(
            "unknown or non-configurable lint rule id `{rule_id}`"
        ));
    }

    Ok(LintRuleSeverityOverride {
        rule_id: rule_id.to_string(),
        severity: parse_lint_severity(severity.trim())?,
    })
}

#[cfg(feature = "analysis")]
fn parse_lint_rule_id(value: &str) -> Result<String, String> {
    if value.trim().is_empty() {
        return Err("rule id must not be empty".to_string());
    }
    if configurable_rule_descriptor(value).is_none() {
        return Err(format!(
            "unknown or non-configurable lint rule id `{value}`"
        ));
    }
    Ok(value.to_string())
}

#[cfg(feature = "fixes")]
fn parse_fix_rule_id(value: &str) -> Result<String, String> {
    let Some(descriptor) = configurable_rule_descriptor(value) else {
        return Err(format!(
            "unknown or non-configurable lint rule id `{value}`"
        ));
    };
    if !descriptor.fixable {
        return Err(format!("lint rule `{value}` does not provide fixes"));
    }
    Ok(value.to_string())
}

#[cfg(feature = "fixes")]
fn parse_fix_id(value: &str) -> Result<merman_analysis::FixId, String> {
    value
        .parse::<merman_analysis::FixId>()
        .map_err(|error| error.to_string())
}

#[cfg(feature = "analysis")]
fn parse_lint_profile(value: &str) -> Result<AnalysisRuleProfile, String> {
    match value.to_ascii_lowercase().as_str() {
        "core" => Ok(AnalysisRuleProfile::Core),
        "recommended" => Ok(AnalysisRuleProfile::Recommended),
        "strict" => Ok(AnalysisRuleProfile::Strict),
        _ => Err("expected profile core, recommended, or strict".to_string()),
    }
}

#[cfg(feature = "analysis")]
fn parse_lint_severity(value: &str) -> Result<DiagnosticSeverity, String> {
    match value.to_ascii_lowercase().as_str() {
        "error" => Ok(DiagnosticSeverity::Error),
        "warning" | "warn" => Ok(DiagnosticSeverity::Warning),
        "info" => Ok(DiagnosticSeverity::Info),
        "hint" => Ok(DiagnosticSeverity::Hint),
        _ => Err("expected severity error, warning, info, or hint".to_string()),
    }
}

#[cfg(any(feature = "png", feature = "jpeg"))]
fn parse_positive_u32(value: &str) -> Result<u32, String> {
    let parsed = value
        .parse::<u32>()
        .map_err(|_| "expected a positive integer".to_string())?;
    if parsed == 0 {
        return Err("expected a positive integer".to_string());
    }
    Ok(parsed)
}

fn parse_positive_u64(value: &str) -> Result<u64, String> {
    let parsed = value
        .parse::<u64>()
        .map_err(|_| "expected a positive integer".to_string())?;
    if parsed == 0 {
        return Err("expected a positive integer".to_string());
    }
    Ok(parsed)
}

#[cfg(any(feature = "png", feature = "jpeg", feature = "pdf"))]
fn parse_positive_f32(value: &str) -> Result<f32, String> {
    let parsed = value
        .parse::<f32>()
        .map_err(|_| "expected a positive number".to_string())?;
    if !(parsed.is_finite() && parsed > 0.0) {
        return Err("expected a positive number".to_string());
    }
    Ok(parsed)
}

#[cfg(feature = "svg")]
fn parse_positive_f64(value: &str) -> Result<f64, String> {
    let parsed = value
        .parse::<f64>()
        .map_err(|_| "expected a positive number".to_string())?;
    if !(parsed.is_finite() && parsed > 0.0) {
        return Err("expected a positive number".to_string());
    }
    Ok(parsed)
}

#[cfg(feature = "svg")]
fn parse_mmdc_positive_integer(value: &str) -> Result<f64, String> {
    let value = value.trim_start();
    let (negative, digits) = match value.as_bytes().first() {
        Some(b'+') => (false, &value[1..]),
        Some(b'-') => (true, &value[1..]),
        _ => (false, value),
    };
    let digit_count = digits
        .as_bytes()
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if negative || digit_count == 0 {
        return Err("expected a positive integer".to_string());
    }
    let parsed = digits[..digit_count]
        .parse::<u64>()
        .map_err(|_| "expected a positive integer".to_string())?;
    if parsed == 0 {
        return Err("expected a positive integer".to_string());
    }
    Ok(parsed as f64)
}

fn parse_civil_date(value: &str) -> Result<CivilDate, String> {
    CivilDate::from_str(value).map_err(|_| {
        "expected a canonical civil date such as YYYY-MM-DD or +10000-MM-DD".to_string()
    })
}

fn parse_fixed_local_offset_minutes(value: &str) -> Result<i32, String> {
    let parsed = value
        .parse::<i32>()
        .map_err(|_| "expected a timezone offset in minutes".to_string())?;
    if UtcOffset::from_minutes(parsed).is_none() {
        return Err("expected a timezone offset in minutes between -1439 and 1439".to_string());
    }
    Ok(parsed)
}

fn parse_fixed_unix_millis(value: &str) -> Result<i64, String> {
    let parsed = value
        .parse::<i64>()
        .map_err(|_| "expected an integer Unix timestamp in milliseconds".to_string())?;
    if !(-MAX_FIXED_UNIX_MILLIS..=MAX_FIXED_UNIX_MILLIS).contains(&parsed) {
        return Err(format!(
            "expected Unix milliseconds between -{MAX_FIXED_UNIX_MILLIS} and {MAX_FIXED_UNIX_MILLIS}"
        ));
    }
    Ok(parsed)
}

#[cfg(all(
    test,
    any(feature = "svg", feature = "pdf", feature = "png", feature = "jpeg")
))]
mod tests {
    use super::*;

    #[cfg(feature = "native-fonts")]
    #[test]
    fn font_byte_sizes_accept_positive_integers_and_check_overflow() {
        for (size, bytes) in [
            ("42", 42),
            ("2KiB", 2048),
            ("256MiB", 256 << 20),
            ("1GiB", 1 << 30),
        ] {
            assert_eq!(parse_font_max_bytes(size), Ok(bytes));
        }
        assert_eq!(
            parse_font_max_bytes(&usize::MAX.to_string()),
            Ok(usize::MAX)
        );
        for size in ["", "0", "0MiB", "-1", "+1", "1.5MiB", "1 MiB", "1MB", "MiB"] {
            assert!(parse_font_max_bytes(size).is_err(), "{size:?}");
        }
        assert!(parse_font_max_bytes(&format!("{}0", usize::MAX)).is_err());
        assert!(parse_font_max_bytes(&format!("{}MiB", (usize::MAX >> 20) + 1)).is_err());
    }

    #[cfg(feature = "svg")]
    #[test]
    fn mmdc_dimensions_follow_the_pinned_parse_int_contract() {
        for (value, expected) in [
            ("800", 800.0),
            ("800.5", 800.0),
            ("800px", 800.0),
            ("1e308", 1.0),
        ] {
            let cli =
                Cli::try_parse_from(["merman-cli", "mmdc", "-i", "-", "-o", "-", "--width", value])
                    .expect("mmdc dimension should parse");
            let RawCommand::Mmdc(args) = cli.command else {
                panic!("expected mmdc command");
            };
            assert_eq!(args.render.container_width, expected);
        }

        for value in ["0", "-1", "pixels"] {
            assert!(
                Cli::try_parse_from([
                    "merman-cli",
                    "mmdc",
                    "-i",
                    "-",
                    "-o",
                    "-",
                    "--height",
                    value,
                ])
                .is_err(),
                "invalid mmdc dimension must be rejected: {value}"
            );
        }
    }

    #[cfg(feature = "pdf")]
    #[test]
    fn documented_pdf_budget_flags_are_accepted() {
        for args in [
            [
                "merman-cli",
                "render",
                "-",
                "--format",
                "pdf",
                "--pdf-max-filter-pixels",
                "1",
            ]
            .as_slice(),
            [
                "merman-cli",
                "render",
                "-",
                "--format",
                "pdf",
                "--pdf-filter-unbounded",
            ]
            .as_slice(),
        ] {
            assert!(
                Cli::try_parse_from(args).is_ok(),
                "documented PDF flag must parse: {args:?}"
            );
        }
    }

    #[cfg(all(feature = "parallel-markdown", any(feature = "png", feature = "jpeg")))]
    #[test]
    fn unified_scheduling_weight_limit_is_accepted() {
        #[cfg(feature = "png")]
        let format = "png";
        #[cfg(all(not(feature = "png"), feature = "jpeg"))]
        let format = "jpg";
        let args = [
            "merman-cli",
            "batch",
            "input.md",
            "--format",
            format,
            "--resource-limit",
            "max_scheduling_weight_bytes=1048576",
        ];
        assert!(
            Cli::try_parse_from(args).is_ok(),
            "unified scheduling weight must parse"
        );
    }
}
