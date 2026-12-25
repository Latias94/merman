#[cfg(feature = "svg")]
use super::LayoutRenderCliArgs;
#[cfg(any(feature = "svg", feature = "ascii", feature = "rustdoc"))]
use super::OperationCliArgs;
#[cfg(feature = "analysis")]
use super::RuntimeCliArgs;
#[cfg(any(feature = "svg", feature = "ascii", feature = "analysis"))]
use super::parsers::*;
use super::{DetectResourceCliArgs, ParseCliArgs, ResourceCliArgs};
#[cfg(any(feature = "svg", feature = "ascii"))]
use clap::Subcommand;
#[cfg(feature = "analysis")]
use clap::ValueEnum;
use clap::{Args as ClapArgs, ValueHint};
#[cfg(any(feature = "svg", feature = "ascii"))]
use merman::theme::{Appearance, BuiltinPreset};
#[cfg(feature = "analysis")]
use merman_analysis::{AnalysisRuleProfile, DiagnosticSeverity};
use std::path::PathBuf;

#[cfg(any(feature = "svg", feature = "ascii"))]
#[derive(Debug, ClapArgs)]
pub(crate) struct ThemeArgs {
    #[command(subcommand)]
    pub(crate) command: ThemeCommand,
}

#[cfg(any(feature = "svg", feature = "ascii"))]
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

#[cfg(any(feature = "svg", feature = "ascii"))]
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

#[cfg(any(feature = "svg", feature = "ascii"))]
#[derive(Debug, ClapArgs)]
pub(crate) struct ThemeCheckArgs {
    /// Theme document JSON file. Omit it when piping stdin, or use `-` to read stdin explicitly.
    #[arg(value_name = "FILE", value_hint = ValueHint::FilePath)]
    pub(crate) input: Option<PathBuf>,

    /// Check only this appearance. When omitted, check all available appearances, including those inherited via `extends`.
    #[arg(long, value_parser = appearance_value_parser())]
    pub(crate) appearance: Option<Appearance>,

    /// Exit with status 1 if any checked appearance misses a contrast target.
    #[arg(long)]
    pub(crate) strict_contrast: bool,

    /// Print JSON with an aggregate `ok` and, when checking multiple appearances, per-appearance results in `appearances`.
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

    /// Maximum number of Rustdoc diagram variants rendered concurrently.
    #[cfg(feature = "parallel-markdown")]
    #[arg(short = 'j', long, value_parser = super::parse_positive_usize)]
    pub(crate) jobs: Option<usize>,

    #[command(flatten)]
    pub(crate) resources: super::ResourceCliArgs,

    /// Suppress non-error progress output.
    #[arg(short, long)]
    pub(crate) quiet: bool,

    #[command(flatten)]
    pub(crate) operation: OperationCliArgs,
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

    /// Explain the layout backend and its source on stderr.
    #[arg(long, help_heading = "Layout controls")]
    pub(crate) explain_layout: bool,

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

    /// Input compatibility policy (`mermaid-12` or `mermaid-13`).
    #[arg(
        long,
        value_name = "POLICY",
        value_parser = merman::CompatibilityPolicy::parse,
        help_heading = "Analysis options",
        hide_short_help = true
    )]
    pub(crate) compat: Option<merman::CompatibilityPolicy>,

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
