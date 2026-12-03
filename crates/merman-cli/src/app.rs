use crate::cli::{Cli, RawCommand};
use crate::error::CliError;
#[cfg(any(feature = "svg", feature = "ascii"))]
use crate::invocation::ColorEnvironment;
use crate::invocation::InvocationFacts;
use crate::runtime::{RunContext, SharedWriter};
use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{CommandFactory, FromArgMatches};
use std::env;
use std::ffi::{OsStr, OsString};
use std::io::{self, IsTerminal};
use std::process::ExitCode;

/// Canonical manual-page release date shared by generated distribution assets
/// and distribution asset contract tests.
pub const CLI_MANPAGE_DATE: &str = "2026-08-15";

#[cfg(all(
    test,
    feature = "analysis",
    feature = "ascii",
    feature = "diagram-kanban",
    feature = "fixes",
    feature = "icons",
    feature = "jpeg",
    feature = "layout-cytoscape",
    feature = "layout-dagre",
    feature = "layout-elk",
    not(feature = "layout-shoal"),
    feature = "markdown",
    feature = "math",
    feature = "native-fonts",
    feature = "network-icons",
    feature = "outlined-svg",
    feature = "parallel-markdown",
    feature = "pdf",
    feature = "platform-system-font-query",
    feature = "png",
    feature = "rustdoc",
    feature = "shell-completions",
    feature = "svg",
    feature = "system-clock",
    feature = "system-random",
    feature = "system-timezone",
    feature = "system-timing"
))]
mod distribution_assets;

struct ProcessSnapshot {
    args: Vec<OsString>,
    cwd: io::Result<std::path::PathBuf>,
    stdin_is_terminal: bool,
    #[cfg(any(feature = "svg", feature = "ascii"))]
    stdout_is_terminal: bool,
    #[cfg(any(feature = "svg", feature = "ascii"))]
    color: ColorEnvironment,
}

impl ProcessSnapshot {
    fn system_with_args(args: Vec<OsString>) -> Self {
        Self {
            args,
            cwd: env::current_dir(),
            stdin_is_terminal: io::stdin().is_terminal(),
            #[cfg(any(feature = "svg", feature = "ascii"))]
            stdout_is_terminal: io::stdout().is_terminal(),
            #[cfg(any(feature = "svg", feature = "ascii"))]
            color: ColorEnvironment {
                no_color: nonempty_environment_value(env::var_os("NO_COLOR").as_deref()),
                #[cfg(feature = "ascii")]
                force_color: env::var_os("CLICOLOR_FORCE")
                    .is_some_and(|value| value != OsStr::new("") && value != OsStr::new("0")),
                #[cfg(feature = "ascii")]
                colorterm: env::var("COLORTERM").ok(),
                #[cfg(feature = "ascii")]
                term: env::var("TERM").ok(),
                #[cfg(feature = "ascii")]
                windows_vt: stdout_supports_windows_vt(),
                #[cfg(feature = "ascii")]
                wt_session: nonempty_environment_value(env::var_os("WT_SESSION").as_deref()),
            },
        }
    }

    fn into_facts(self, require_working_directory: bool) -> io::Result<InvocationFacts> {
        let cwd = match self.cwd {
            Ok(cwd) => Some(cwd),
            Err(_) if !require_working_directory => None,
            Err(error) => return Err(error),
        };
        Ok(InvocationFacts {
            cwd,
            stdin_is_terminal: self.stdin_is_terminal,
            #[cfg(any(feature = "svg", feature = "ascii"))]
            stdout_is_terminal: self.stdout_is_terminal,
            #[cfg(any(feature = "svg", feature = "ascii"))]
            color: self.color,
        })
    }
}

#[cfg(all(feature = "ascii", windows))]
fn stdout_supports_windows_vt() -> bool {
    const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
    const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;
    unsafe extern "system" {
        fn GetStdHandle(nStdHandle: u32) -> *mut std::ffi::c_void;
        fn GetConsoleMode(hConsoleHandle: *mut std::ffi::c_void, lpMode: *mut u32) -> i32;
    }
    let handle = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    if handle.is_null() || handle as isize == -1 {
        return false;
    }
    let mut mode = 0u32;
    let ok = unsafe { GetConsoleMode(handle, &mut mode) != 0 };
    ok && (mode & ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0
}

#[cfg(all(feature = "ascii", not(windows)))]
const fn stdout_supports_windows_vt() -> bool {
    false
}

pub(crate) struct CliApp {
    process: ProcessSnapshot,
    context: RunContext,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ErrorOutputMode {
    Human,
    #[cfg(feature = "ascii")]
    AsciiReportJson,
}

impl ErrorOutputMode {
    const fn emits_human_text(self) -> bool {
        matches!(self, Self::Human)
    }
}

const VERSION_LINE: &str = concat!("merman-cli ", env!("CARGO_PKG_VERSION"), "\n");

fn is_root_version_fast_path(args: &[OsString]) -> bool {
    args.len() == 2 && matches!(args[1].to_str(), Some("--version" | "-V"))
}

/// Runs the CLI with the process arguments, working directory, environment, and standard streams.
pub fn run_system() -> ExitCode {
    let args: Vec<OsString> = env::args_os().collect();
    if is_root_version_fast_path(&args) {
        use std::io::Write as _;
        return match io::stdout().write_all(VERSION_LINE.as_bytes()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(source) => CliError::stream("stdout", source).exit_code(),
        };
    }
    CliApp {
        process: ProcessSnapshot::system_with_args(args),
        context: RunContext::system(),
    }
    .execute()
}

impl CliApp {
    fn execute(self) -> ExitCode {
        let Self {
            process,
            mut context,
        } = self;
        if is_root_version_fast_path(&process.args) {
            return match context.stdout.write_all(VERSION_LINE.as_bytes()) {
                Ok(()) => ExitCode::SUCCESS,
                Err(source) => CliError::stream("stdout", source).exit_code(),
            };
        }
        let error_output = error_output_mode(&process.args);
        let cli = match parse_cli(&process.args, process.stdin_is_terminal) {
            Ok(cli) => cli,
            Err(error) => {
                return print_clap_error(error, &context.stdout, &context.stderr, error_output);
            }
        };
        let facts = match process.into_facts(command_needs_working_directory(&cli.command)) {
            Ok(facts) => facts,
            Err(error) => {
                return report_error(CliError::Io(error), &context.stderr, error_output);
            }
        };
        Self::execute_parsed(cli, facts, &mut context, error_output)
    }

    fn execute_parsed(
        cli: Cli,
        facts: InvocationFacts,
        context: &mut RunContext,
        error_output: ErrorOutputMode,
    ) -> ExitCode {
        let invocation = match crate::invocation::resolve(cli, &facts) {
            Ok(invocation) => invocation,
            Err(error) => {
                if error_output.emits_human_text()
                    && let Some(command) = error.missing_input_command()
                    && let Err(source) = write_command_help_to_stderr(command, &context.stderr)
                {
                    return CliError::stream("stderr", source).exit_code();
                }
                return report_error(error, &context.stderr, error_output);
            }
        };
        if let Err(error) = context.begin_operation(&invocation) {
            return report_error(error, &context.stderr, error_output);
        }
        let preflight = match facts.cwd.as_deref() {
            Some(cwd) => crate::output::preflight(invocation, cwd, context),
            None => crate::output::LocalPreflight::path_free(invocation),
        };
        let preflight = match preflight {
            Ok(preflight) => preflight,
            Err(error) => {
                context.finish_operation();
                return report_error(error, &context.stderr, error_output);
            }
        };
        run_preflight(preflight, context, error_output)
    }
}

fn run_preflight(
    preflight: crate::output::LocalPreflight,
    context: &mut RunContext,
    error_output: ErrorOutputMode,
) -> ExitCode {
    let result = crate::commands::run(preflight, context);
    let exit_code = match result {
        Ok(exit_code) => exit_code_from_i32(exit_code),
        Err(error) => report_error_with_control(
            error,
            &context.stderr,
            error_output,
            #[cfg(feature = "markdown")]
            Some(context.operation_control()),
        ),
    };
    context.finish_operation();
    exit_code
}

fn error_output_mode(_args: &[OsString]) -> ErrorOutputMode {
    #[cfg(feature = "ascii")]
    if matches!(
        _args.get(1).and_then(|argument| argument.to_str()),
        Some("render")
    ) && _args
        .iter()
        .skip(2)
        .take_while(|argument| argument.as_os_str() != OsStr::new("--"))
        .any(|argument| argument == OsStr::new("--ascii-report"))
    {
        return ErrorOutputMode::AsciiReportJson;
    }

    ErrorOutputMode::Human
}

fn command_needs_working_directory(command: &RawCommand) -> bool {
    match command {
        RawCommand::Capabilities(_) => false,
        #[cfg(any(feature = "svg", feature = "ascii"))]
        RawCommand::Theme(args) => match &args.command {
            crate::cli::ThemeCommand::List { .. } => false,
            crate::cli::ThemeCommand::Export(args) => args
                .output
                .as_deref()
                .is_some_and(|path| path != std::path::Path::new("-")),
            crate::cli::ThemeCommand::Check(args) => args
                .input
                .as_deref()
                .is_some_and(|path| path != std::path::Path::new("-")),
        },
        #[cfg(feature = "analysis")]
        RawCommand::LintRules(_) => false,
        #[cfg(feature = "shell-completions")]
        RawCommand::Completion(_) => false,
        _ => true,
    }
}

fn cli_command_base() -> clap::Command {
    let command = Cli::command()
        .mut_subcommand("detect", |subcommand| {
            subcommand.after_help(
                "More options: `merman-cli detect --help` shows source resource controls.",
            )
        })
        .mut_subcommand("parse", |subcommand| {
            subcommand.after_help(
                "More options: `merman-cli parse --help` shows configuration, runtime, and resource controls.",
            )
        });
    #[cfg(any(feature = "svg", feature = "ascii"))]
    let command = command.mut_subcommand("render", crate::cli::configure_render_help);
    #[cfg(feature = "markdown")]
    let command = command.mut_subcommand("batch", |subcommand| {
        subcommand.after_help(
            "Examples:\n  merman-cli batch README.md\n\nMore options: `merman-cli batch --help` shows advanced renderer, resource, and security controls.",
        )
    });
    #[cfg(feature = "analysis")]
    let command = command
        .mut_subcommand("lint", |subcommand| {
            subcommand.after_help(
                "Examples:\n  merman-cli lint diagram.mmd\n  merman-cli lint --format json diagram.mmd\n\nMore options: `merman-cli lint --help` shows advanced rule, runtime, and resource controls.",
            )
        });
    #[cfg(feature = "fixes")]
    let command = command.mut_subcommand("fix", |subcommand| {
            subcommand.after_help(
                "Examples:\n  merman-cli fix --check diagram.mmd\n  merman-cli fix --diff diagram.mmd\n\nMore options: `merman-cli fix --help` shows advanced rule, runtime, and resource controls.",
            )
        });
    #[cfg(feature = "shell-completions")]
    let command = command.mut_subcommand("completion", |subcommand| {
        subcommand
            .after_help("Examples:\n  merman-cli completion bash\n  merman-cli completion zsh")
    });
    #[cfg(feature = "svg")]
    let command = command
        .mut_subcommand("layout", |subcommand| {
            subcommand.after_help(
                "More options: `merman-cli layout --help` shows layout, configuration, runtime, operation, and resource controls.",
            )
        })
        .mut_subcommand("mmdc", |subcommand| {
            subcommand.after_help(
                "Examples:\n  merman-cli mmdc -i diagram.mmd -o diagram.svg\n\nMore options: `merman-cli mmdc --help` shows advanced compatibility, renderer, resource, and security controls.",
            )
        });
    command
}

#[cfg(test)]
pub(crate) fn cli_command() -> clap::Command {
    let command = cli_command_base();
    let help = root_help(&command);
    command.override_help(help)
}

#[cfg(feature = "shell-completions")]
pub(crate) fn completion_script(shell: clap_complete::aot::Shell) -> Vec<u8> {
    let mut command = cli_command_base();
    if shell == clap_complete::aot::Shell::Bash {
        // The Bash generator uses different separators for the binary name and
        // command path. Give its internal root an already-normalized name so a
        // hyphenated executable reaches the generated subcommand branches.
        command = command.name("merman__cli");
        command.build();
    }
    let mut output = Vec::new();
    clap_complete::aot::generate(shell, &mut command, "merman-cli", &mut output);
    output
}

fn is_root_help_error(
    kind: ErrorKind,
    root_mmdc_compatibility: bool,
    parse_args: &[OsString],
) -> bool {
    if root_mmdc_compatibility {
        return false;
    }
    match kind {
        ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => parse_args.len() <= 1,
        ErrorKind::DisplayHelp => {
            parse_args
                .get(1)
                .and_then(|arg| arg.to_str())
                .is_some_and(|first| {
                    matches!(first, "-h" | "--help") || (first == "help" && parse_args.len() == 2)
                })
        }
        _ => false,
    }
}

fn parse_cli(args: &[OsString], _stdin_is_terminal: bool) -> Result<Cli, clap::Error> {
    let mut command = cli_command_base();
    let normalized_args = root_mmdc_compatibility_args(&command, args);
    let root_mmdc_compatibility = normalized_args.is_some();
    let parse_args = normalized_args.as_deref().unwrap_or(args);
    match command.try_get_matches_from_mut(parse_args) {
        Ok(mut matches) => {
            let cli = Cli::from_arg_matches_mut(&mut matches)?;
            #[cfg(feature = "svg")]
            if root_mmdc_compatibility
                && _stdin_is_terminal
                && matches!(&cli.command, RawCommand::Mmdc(args) if args.input_file.is_none())
            {
                return Err(clap::Error::raw(
                    ErrorKind::MissingRequiredArgument,
                    "root-level mmdc options require `-i INPUT` when stdin is a terminal. Use `-i -` to read stdin or `merman-cli render INPUT` for native rendering.",
                )
                .with_cmd(&command));
            }
            Ok(cli)
        }
        Err(error) => {
            if is_root_help_error(error.kind(), root_mmdc_compatibility, parse_args) {
                let help = root_help(&command);
                let mut root_command = command.override_help(help);
                return Err(root_command
                    .try_get_matches_from_mut(parse_args)
                    .expect_err("root help invocation must still terminate with clap help error"));
            }
            if let Some(message) = superseded_resource_message(&error, parse_args, &command) {
                return Err(
                    clap::Error::raw(ErrorKind::UnknownArgument, message).with_cmd(&command)
                );
            }
            if !root_mmdc_compatibility
                && let Some(argument) = removed_root_render_flag(error.kind(), args)
            {
                return Err(clap::Error::raw(
                    ErrorKind::UnknownArgument,
                    removed_root_render_message(argument),
                )
                .with_cmd(&command));
            }
            Err(error)
        }
    }
}

fn root_mmdc_compatibility_args(
    command: &clap::Command,
    args: &[OsString],
) -> Option<Vec<OsString>> {
    let argument = args.get(1)?.to_string_lossy();
    if !is_mmdc_option(command, &argument) {
        return None;
    }

    let mut normalized = Vec::with_capacity(args.len() + 1);
    normalized.push(args.first()?.clone());
    normalized.push(OsString::from("mmdc"));
    normalized.extend(args.iter().skip(1).cloned());
    Some(normalized)
}

fn is_mmdc_option(command: &clap::Command, argument: &str) -> bool {
    if matches!(argument, "--help" | "--version" | "-h" | "-V") {
        return false;
    }
    let Some(option) = argument
        .strip_prefix('-')
        .filter(|option| !option.is_empty())
    else {
        return false;
    };
    let Some(mmdc) = command.find_subcommand("mmdc") else {
        return false;
    };
    if let Some(long) = option.strip_prefix('-') {
        let name = long.split_once('=').map_or(long, |(name, _)| name);
        return !name.is_empty()
            && mmdc.get_arguments().any(|candidate| {
                candidate.get_long() == Some(name)
                    || candidate
                        .get_all_aliases()
                        .is_some_and(|aliases| aliases.contains(&name))
            });
    }
    let Some(short) = option.chars().next() else {
        return false;
    };
    mmdc.get_arguments().any(|candidate| {
        candidate.get_short() == Some(short)
            || candidate
                .get_all_short_aliases()
                .is_some_and(|aliases| aliases.contains(&short))
    })
}

fn superseded_resource_message(
    error: &clap::Error,
    args: &[OsString],
    command: &clap::Command,
) -> Option<String> {
    if error.kind() != ErrorKind::UnknownArgument {
        return None;
    }
    let Some(ContextValue::String(argument)) = error.get(ContextKind::InvalidArg) else {
        return None;
    };
    let supplied = args
        .iter()
        .skip(1)
        .take_while(|token| token.as_os_str() != OsStr::new("--"))
        .any(|token| {
            token
                .as_encoded_bytes()
                .strip_prefix(argument.as_bytes())
                .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with(b"="))
        });
    if !supplied {
        return None;
    }
    let replacement = match argument.as_str() {
        "--max-source-bytes" => "`--resource-limit max_source_bytes=BYTES`",
        "--encoding-parallel-budget-mib" | "--encoding-memory-budget-mib" => {
            let subcommand = args
                .get(1)
                .and_then(|name| name.to_str())
                .and_then(|name| command.find_subcommand(name));
            let Some(subcommand) = subcommand else {
                return Some(format!(
                    "`{argument}` was removed. Encoding budgets apply only to raster/PDF rendering commands."
                ));
            };
            let name = subcommand.get_name();
            if !matches!(name, "render" | "batch" | "mmdc") {
                return Some(format!(
                    "`{argument}` was removed. Encoding budgets apply only to raster/PDF rendering commands, not `{name}`."
                ));
            }
            if subcommand
                .get_arguments()
                .any(|argument| argument.get_long() == Some("jobs"))
            {
                "`--resource-limit max_scheduling_weight_bytes=BYTES` for raster/PDF work and `--jobs` for Markdown chart concurrency"
            } else {
                "`--resource-limit max_scheduling_weight_bytes=BYTES` for raster/PDF rendering"
            }
        }
        _ => return None,
    };

    Some(format!("`{argument}` was removed. Use {replacement}."))
}

// Flags from the historical root-level renderer that are NOT already intercepted by
// `root_mmdc_compatibility_args` (when `svg` is compiled) or `superseded_resource_message`.
const REMOVED_ROOT_RENDER_LONG_FLAGS: &[&str] = &[
    "--id",
    "--suppress-errors",
    "--sequence-mirror-actors",
    #[cfg(feature = "ascii")]
    "--ascii-charset",
    #[cfg(feature = "ascii")]
    "--ascii-width-profile",
    #[cfg(feature = "ascii")]
    "--ascii-direction",
    #[cfg(feature = "ascii")]
    "--ascii-color",
    #[cfg(feature = "ascii")]
    "--xychart-vertical-plot-height",
    #[cfg(feature = "ascii")]
    "--xychart-category-band-width",
    #[cfg(feature = "ascii")]
    "--xychart-horizontal-plot-width",
    #[cfg(feature = "ascii")]
    "--ascii-max-grid-cells",
    #[cfg(not(feature = "svg"))]
    "--output",
    #[cfg(not(feature = "svg"))]
    "--out",
    #[cfg(not(feature = "svg"))]
    "--format",
    #[cfg(not(feature = "svg"))]
    "--theme",
    #[cfg(not(feature = "svg"))]
    "--config-file",
    #[cfg(not(feature = "svg"))]
    "--quiet",
    #[cfg(not(feature = "svg"))]
    "--resource-profile",
    #[cfg(not(feature = "svg"))]
    "--runtime",
    #[cfg(all(not(feature = "svg"), feature = "system-clock"))]
    "--system-clock",
    #[cfg(all(not(feature = "svg"), feature = "system-timezone"))]
    "--system-timezone",
    #[cfg(all(not(feature = "svg"), feature = "system-random"))]
    "--system-random",
    #[cfg(all(not(feature = "svg"), feature = "system-timing"))]
    "--system-timing",
    #[cfg(not(feature = "svg"))]
    "--fixed-today",
    #[cfg(not(feature = "svg"))]
    "--fixed-local-offset-minutes",
];

const REMOVED_ROOT_RENDER_SHORT_FLAGS: &[&str] = &[
    #[cfg(not(feature = "svg"))]
    "-o",
    #[cfg(not(feature = "svg"))]
    "-q",
];

fn removed_root_render_flag(kind: ErrorKind, args: &[OsString]) -> Option<&str> {
    if !matches!(
        kind,
        ErrorKind::UnknownArgument | ErrorKind::InvalidSubcommand
    ) || !cfg!(any(feature = "svg", feature = "ascii"))
    {
        return None;
    }
    let argument = args.get(1).and_then(|value| value.to_str())?;
    let long_name = argument.split_once('=').map_or(argument, |(name, _)| name);
    if REMOVED_ROOT_RENDER_LONG_FLAGS.contains(&long_name)
        || REMOVED_ROOT_RENDER_SHORT_FLAGS
            .iter()
            .any(|flag| argument == *flag || argument.starts_with(flag) && argument.len() > 2)
        || looks_like_removed_root_input(argument)
    {
        Some(argument)
    } else {
        None
    }
}

fn removed_root_render_message(argument: &str) -> String {
    let mut message = format!("root-level rendering syntax `{argument}` was removed");
    if cfg!(feature = "svg") {
        message.push_str(&format!(
            "\nuse `merman-cli mmdc ...` for the pinned mmdc@{} interface",
            merman::baseline::PINNED_MERMAID_CLI_VERSION
        ));
    }
    if cfg!(any(feature = "svg", feature = "ascii")) {
        message.push_str("\nuse `merman-cli render ...` for native single-diagram output");
    }
    if cfg!(feature = "markdown") {
        message.push_str("\nuse `merman-cli batch ...` for native Markdown documents");
    }
    message
}

fn looks_like_removed_root_input(argument: &str) -> bool {
    if argument.starts_with('-') {
        return false;
    }
    std::path::Path::new(argument)
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "mmd" | "mermaid" | "md" | "markdown" | "mdx" | "svg"
            )
        })
}

const ROOT_HELP_GROUPS: [(&str, &[&str]); 5] = [
    ("Native rendering:", &["render", "batch"]),
    ("Documentation:", &["rustdoc"]),
    ("Analysis:", &["lint", "fix"]),
    ("Compatibility:", &["mmdc"]),
    (
        "Capabilities and tooling:",
        &[
            "detect",
            "parse",
            "layout",
            "theme",
            "capabilities",
            "lint-rules",
            "completion",
        ],
    ),
];

fn root_help(command: &clap::Command) -> String {
    let mut output = format!(
        "{}\n\nUsage: merman-cli <COMMAND> [ARGS]\n",
        command
            .get_about()
            .map(ToString::to_string)
            .unwrap_or_default()
    );
    for (heading, names) in ROOT_HELP_GROUPS {
        let commands = names
            .iter()
            .filter_map(|name| command.find_subcommand(name))
            .collect::<Vec<_>>();
        if commands.is_empty() {
            continue;
        }
        output.push('\n');
        output.push_str(heading);
        output.push('\n');
        for subcommand in commands {
            let about = subcommand
                .get_about()
                .map(ToString::to_string)
                .unwrap_or_default();
            output.push_str(&format!("  {:<14} {about}\n", subcommand.get_name()));
        }
    }
    output.push_str("\nOptions:\n  -h, --help     Print help\n  -V, --version  Print version\n");
    output
}

#[cfg(any(feature = "svg", feature = "ascii"))]
fn nonempty_environment_value(value: Option<&OsStr>) -> bool {
    value.is_some_and(|value| !value.is_empty())
}

fn write_command_help_to_stderr(name: &str, stderr: &SharedWriter) -> io::Result<()> {
    let mut root = cli_command_base();
    root.build();
    let mut subcommand = &mut root;
    for part in name.split_ascii_whitespace() {
        let Some(child) = subcommand.find_subcommand_mut(part) else {
            return Ok(());
        };
        subcommand = child;
    }
    let mut help = Vec::new();
    subcommand.write_help(&mut help)?;
    stderr.write_all(&help)?;
    stderr.write_all(b"\n\n")
}

fn print_clap_error(
    error: clap::Error,
    stdout: &SharedWriter,
    stderr: &SharedWriter,
    error_output: ErrorOutputMode,
) -> ExitCode {
    if !error_output.emits_human_text() && error.use_stderr() {
        return report_error(
            CliError::InvalidInput(error.to_string()),
            stderr,
            error_output,
        );
    }
    let exit_code = error.exit_code();
    let (stream, destination) = if error.use_stderr() {
        ("stderr", stderr)
    } else {
        ("stdout", stdout)
    };
    let rendered = error.render().to_string();
    let terminal_safe = merman::normalize_terminal_text(&rendered);
    match destination.write_all(terminal_safe.as_bytes()) {
        Ok(()) => exit_code_from_i32(exit_code),
        Err(source) => CliError::stream(stream, source).exit_code(),
    }
}

fn report_error(error: CliError, stderr: &SharedWriter, error_output: ErrorOutputMode) -> ExitCode {
    report_error_with_control(
        error,
        stderr,
        error_output,
        #[cfg(feature = "markdown")]
        None,
    )
}

fn report_error_with_control(
    error: CliError,
    stderr: &SharedWriter,
    _error_output: ErrorOutputMode,
    #[cfg(feature = "markdown")] control: Option<&merman::OperationControl>,
) -> ExitCode {
    if error.is_broken_stdout_pipe() {
        return ExitCode::SUCCESS;
    }
    let exit_code = error.exit_code();
    #[cfg(feature = "ascii")]
    if _error_output == ErrorOutputMode::AsciiReportJson {
        let mut bytes = match serde_json::to_vec(&error.ascii_error_report()) {
            Ok(bytes) => bytes,
            Err(source) => return CliError::json_output(source).exit_code(),
        };
        bytes.push(b'\n');
        return match stderr.write_all(&bytes) {
            Ok(()) => exit_code,
            Err(source) => CliError::stream("stderr", source).exit_code(),
        };
    }

    #[cfg(feature = "markdown")]
    match &error {
        CliError::ChartFailures(errors) => {
            return stream_error_bundle(errors, None, exit_code, stderr, control);
        }
        #[cfg(feature = "rustdoc")]
        CliError::RustdocStaleBundle(errors) => {
            return stream_error_bundle(
                errors,
                Some("help: run 'merman-cli rustdoc build'"),
                exit_code,
                stderr,
                control,
            );
        }
        _ => {}
    }

    match stderr.with_writer(|stderr| writeln!(stderr, "{error}")) {
        Ok(()) => exit_code,
        Err(source) => CliError::stream("stderr", source).exit_code(),
    }
}

#[cfg(feature = "markdown")]
fn stream_error_bundle(
    errors: &[CliError],
    trailer: Option<&str>,
    exit_code: ExitCode,
    stderr: &SharedWriter,
    control: Option<&merman::OperationControl>,
) -> ExitCode {
    let result = stderr.with_writer(|stderr| {
        let mut reported_primary = false;
        for (index, item) in errors.iter().enumerate() {
            if let Some(control) = control
                && let Err(cancelled) = control.checkpoint_at(merman::OperationPhase::Emit)
            {
                let remaining = &errors[index..];
                let mut omitted = remaining.len();
                // A later failure may be the first one that explains the selected exit code.
                if !reported_primary
                    && let Some(primary) = remaining
                        .iter()
                        .find(|error| error.exit_code() == exit_code)
                {
                    writeln!(stderr, "{primary}")?;
                    omitted -= 1;
                }
                if omitted > 0 {
                    writeln!(
                        stderr,
                        "{omitted} additional failure(s) omitted ({})",
                        cancelled.reason
                    )?;
                }
                break;
            }
            writeln!(stderr, "{item}")?;
            reported_primary |= item.exit_code() == exit_code;
        }
        if let Some(trailer) = trailer {
            writeln!(stderr, "{trailer}")?;
        }
        Ok(())
    });
    match result {
        Ok(()) => exit_code,
        Err(source) => CliError::stream("stderr", source).exit_code(),
    }
}

fn exit_code_from_i32(exit_code: i32) -> ExitCode {
    u8::try_from(exit_code)
        .map(ExitCode::from)
        .unwrap_or(ExitCode::FAILURE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Read, Write};
    use std::path::PathBuf;
    #[cfg(any(
        feature = "analysis",
        feature = "svg",
        feature = "ascii",
        feature = "markdown",
        feature = "network-icons"
    ))]
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    struct CaptureWriter(Arc<Mutex<Vec<u8>>>);

    impl Write for CaptureWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct BrokenPipeWriter;

    impl Write for BrokenPipeWriter {
        fn write(&mut self, _bytes: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct FailingWriter;

    impl Write for FailingWriter {
        fn write(&mut self, _bytes: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("injected stream failure"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    struct CountingReader {
        reads: Arc<AtomicUsize>,
        source: Cursor<Vec<u8>>,
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    impl Read for CountingReader {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            self.source.read(bytes)
        }
    }

    #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
    struct RejectingPublication {
        calls: Arc<AtomicUsize>,
    }

    #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
    impl crate::output::PublicationBackend for RejectingPublication {
        #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
        fn publish_file_verified(
            &mut self,
            _path: &std::path::Path,
            _bytes: &[u8],
            _publications: &crate::output::PublicationGuards,
            _verify: &mut dyn FnMut(&std::path::Path) -> Result<(), CliError>,
        ) -> Result<(), CliError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Err(CliError::Io(io::Error::other(
                "injected publication failure",
            )))
        }

        #[cfg(feature = "markdown")]
        fn acquire_transaction(
            &mut self,
            _publications: &mut crate::output::PublicationGuards,
        ) -> Result<crate::output::AcquiredTransaction, CliError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Err(CliError::Io(io::Error::other(
                "injected publication failure",
            )))
        }
    }

    #[cfg(feature = "markdown")]
    struct RejectingCommitPublication {
        system: crate::output::SystemPublicationBackend,
        commits: Arc<AtomicUsize>,
    }

    #[cfg(feature = "markdown")]
    impl crate::output::PublicationBackend for RejectingCommitPublication {
        #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
        fn publish_file_verified(
            &mut self,
            path: &std::path::Path,
            bytes: &[u8],
            publications: &crate::output::PublicationGuards,
            verify: &mut dyn FnMut(&std::path::Path) -> Result<(), CliError>,
        ) -> Result<(), CliError> {
            self.system
                .publish_file_verified(path, bytes, publications, verify)
        }

        fn acquire_transaction(
            &mut self,
            publications: &mut crate::output::PublicationGuards,
        ) -> Result<crate::output::AcquiredTransaction, CliError> {
            self.system.acquire_transaction(publications)
        }

        fn commit_transaction(
            &mut self,
            ready: merman_fs_tx::engine::ReadyTransaction,
        ) -> Result<(), CliError> {
            #[derive(Clone, Copy)]
            struct InterruptAfterPublish(usize);

            impl merman_fs_tx::engine::TransactionObserver for InterruptAfterPublish {
                fn on_checkpoint(
                    &self,
                    checkpoint: merman_fs_tx::engine::Checkpoint,
                ) -> std::io::Result<()> {
                    assert!(
                        checkpoint
                            != (merman_fs_tx::engine::Checkpoint::CommitAfter { index: self.0 }),
                        "interrupted after publishing an entry"
                    );
                    Ok(())
                }
            }

            self.commits.fetch_add(1, Ordering::SeqCst);
            let interruption = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                ready.with_observer(InterruptAfterPublish(0)).commit()
            }))
            .expect_err("publication should reach the interruption point");
            assert_eq!(
                interruption.downcast_ref::<&str>().copied(),
                Some("interrupted after publishing an entry")
            );
            Err(CliError::Io(io::Error::other(
                "injected transaction commit failure",
            )))
        }
    }

    #[cfg(feature = "network-icons")]
    struct FixtureNetwork {
        calls: Arc<AtomicUsize>,
        cancel: Option<merman::CancelReason>,
    }

    #[cfg(feature = "network-icons")]
    impl merman_icon_fetch::NetworkAcquirer for FixtureNetwork {
        fn fetch(
            &mut self,
            _raw_url: &str,
            _policy: merman_icon_fetch::NetworkPolicy,
            control: &merman::OperationControl,
        ) -> Result<Vec<u8>, merman_icon_fetch::NetworkError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            match self.cancel {
                Some(merman::CancelReason::Requested) => control.cancel(),
                Some(merman::CancelReason::DeadlineExceeded) => {
                    assert!(control.set_deadline(std::time::Duration::ZERO));
                }
                None => {}
            }
            control.checkpoint_at(merman::OperationPhase::Admission)?;
            Ok(br#"{"prefix":"test","icons":{"rocket":{"body":"<path data-injected-network=\"true\"/>"}}}"#.to_vec())
        }
    }

    fn capture() -> (SharedWriter, Arc<Mutex<Vec<u8>>>) {
        let bytes = Arc::new(Mutex::new(Vec::new()));
        (SharedWriter::new(CaptureWriter(Arc::clone(&bytes))), bytes)
    }

    fn snapshot(
        args: &[&str],
        cwd: io::Result<PathBuf>,
        stdin_is_terminal: bool,
    ) -> ProcessSnapshot {
        ProcessSnapshot {
            args: std::iter::once(OsString::from("merman-cli"))
                .chain(args.iter().map(|argument| OsString::from(*argument)))
                .collect(),
            cwd,
            stdin_is_terminal,
            #[cfg(any(feature = "svg", feature = "ascii"))]
            stdout_is_terminal: false,
            #[cfg(any(feature = "svg", feature = "ascii"))]
            color: ColorEnvironment::default(),
        }
    }

    fn execution(
        stdin: impl Read + Send + 'static,
        stdout: SharedWriter,
        stderr: SharedWriter,
    ) -> RunContext {
        RunContext::for_test(Box::new(stdin), stdout, stderr)
    }

    #[cfg(any(feature = "fixes", feature = "svg", feature = "ascii"))]
    fn execution_with_publication(
        stdin: impl Read + Send + 'static,
        stdout: SharedWriter,
        stderr: SharedWriter,
        publication: Box<dyn crate::output::PublicationBackend>,
    ) -> RunContext {
        RunContext::for_test(Box::new(stdin), stdout, stderr).with_publication(publication)
    }

    fn bytes(buffer: &Arc<Mutex<Vec<u8>>>) -> String {
        String::from_utf8(buffer.lock().unwrap().clone()).unwrap()
    }

    #[cfg(feature = "ascii")]
    #[test]
    fn no_color_requires_a_non_empty_value() {
        assert!(!nonempty_environment_value(None));
        assert!(!nonempty_environment_value(Some(OsStr::new(""))));
        assert!(nonempty_environment_value(Some(OsStr::new("0"))));
        assert!(nonempty_environment_value(Some(OsStr::new("1"))));
    }

    #[cfg(all(feature = "math", feature = "diagram-sequence"))]
    #[test]
    fn native_math_fallback_warning_reports_action_and_exact_count() {
        let source = b"sequenceDiagram\nactor A as Line 1<br>valid $$x$$<br>literal $$\nparticipant B\nA->>B: hi\n";
        for (policy, quiet, action) in [
            ("drop", false, "dropped"),
            ("source-text", false, "rendered as source text"),
            ("drop", true, "dropped"),
        ] {
            let (stdout, stdout_bytes) = capture();
            let (stderr, stderr_bytes) = capture();
            let mut args = vec![
                "render",
                "-",
                "-o",
                "-",
                "--svg-pipeline",
                "resvg-safe",
                "--native-math-fallback",
                policy,
            ];
            if quiet {
                args.push("--quiet");
            }
            let app = CliApp {
                process: snapshot(&args, std::env::current_dir(), false),
                context: execution(Cursor::new(source), stdout, stderr),
            };
            let status = app.execute();
            let stderr = bytes(&stderr_bytes);
            assert_eq!(status, ExitCode::SUCCESS, "{stderr}");
            assert_eq!(
                stderr.contains(&format!("warning: native_math_fallback_residual: 2 unavailable math occurrences {action}")),
                !quiet,
                "{stderr}",
            );
            assert_eq!(
                bytes(&stdout_bytes).contains("$$x$$"),
                policy == "source-text"
            );
        }
    }

    #[test]
    fn full_help_groups_commands_by_user_task() {
        let command = cli_command_base();
        let help = root_help(&command);
        #[cfg(any(feature = "svg", feature = "ascii"))]
        assert!(help.contains("Native rendering:\n  render"));
        #[cfg(feature = "analysis")]
        assert!(help.contains("Analysis:\n  lint"));
        #[cfg(feature = "svg")]
        assert!(help.contains("Compatibility:\n  mmdc"));
        assert!(help.contains("Capabilities and tooling:"));
    }

    #[test]
    fn root_help_lists_every_compiled_subcommand() {
        let command = cli_command_base();
        let help = root_help(&command);
        let grouped = ROOT_HELP_GROUPS
            .iter()
            .flat_map(|(_, names)| names.iter().copied())
            .collect::<Vec<_>>();
        let unique = grouped
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            unique.len(),
            grouped.len(),
            "ROOT_HELP_GROUPS must not duplicate subcommands"
        );
        for subcommand in command.get_subcommands() {
            let name = subcommand.get_name();
            assert!(
                unique.contains(name),
                "compiled subcommand `{name}` is missing from ROOT_HELP_GROUPS"
            );
            assert!(
                help.contains(&format!("  {name:<14} ")),
                "compiled subcommand `{name}` is missing from root_help:\n{help}"
            );
        }
    }

    #[test]
    fn removed_root_render_flags_are_not_shadowed_by_mmdc() {
        let command = cli_command_base();
        for flag in REMOVED_ROOT_RENDER_LONG_FLAGS
            .iter()
            .chain(REMOVED_ROOT_RENDER_SHORT_FLAGS.iter())
        {
            assert!(
                !is_mmdc_option(&command, flag),
                "removed_root_render_flag entry `{flag}` is shadowed by mmdc compatibility"
            );
        }
    }

    #[test]
    fn only_commands_that_resolve_paths_require_a_working_directory() {
        assert!(!command_needs_working_directory(&RawCommand::Capabilities(
            crate::cli::CapabilitiesArgs { json: true }
        )));
    }

    #[test]
    fn injected_streams_preserve_help_and_error_channels() {
        for (args, usage) in [
            (&["--help"][..], "Usage: merman-cli <COMMAND>"),
            (
                &["parse", "--help", "--", "--max-source-bytes"],
                "Usage: merman-cli parse",
            ),
        ] {
            let (stdout, stdout_bytes) = capture();
            let (stderr, stderr_bytes) = capture();
            let app = CliApp {
                process: snapshot(args, Ok(PathBuf::from(".")), true),
                context: execution(io::empty(), stdout, stderr),
            };
            assert_eq!(app.execute(), ExitCode::SUCCESS, "{args:?}");
            assert!(bytes(&stdout_bytes).contains(usage), "{args:?}");
            assert!(bytes(&stderr_bytes).is_empty(), "{args:?}");
        }

        for (args, unexpected) in [
            (&["--not-a-command"][..], "--not-a-command"),
            (&["parse", "--typo", "--max-source-bytes=4"], "--typo"),
            (&["parse", "--typo", "--", "--max-source-bytes"], "--typo"),
            (
                &["parse", "first.mmd", "--", "--max-source-bytes"],
                "--max-source-bytes",
            ),
        ] {
            let (stdout, stdout_bytes) = capture();
            let (stderr, stderr_bytes) = capture();
            let app = CliApp {
                process: snapshot(args, Ok(PathBuf::from(".")), true),
                context: execution(io::empty(), stdout, stderr),
            };
            assert_eq!(app.execute(), ExitCode::from(2), "{args:?}");
            assert!(bytes(&stdout_bytes).is_empty(), "{args:?}");
            let stderr = bytes(&stderr_bytes);
            assert!(
                stderr.contains(&format!("unexpected argument '{unexpected}'")),
                "{args:?}: {stderr}"
            );
            assert!(!stderr.contains("was removed"), "{args:?}: {stderr}");
        }
    }

    #[test]
    fn superseded_resource_flags_report_their_replacements_on_stderr() {
        let flag = "--max-source-bytes";
        let attached = format!("{flag}=4");
        for args in [
            &["parse", flag, "4"][..],
            &["parse", attached.as_str()],
            #[cfg(feature = "svg")]
            &["-i", "-", attached.as_str()],
        ] {
            let (stdout, stdout_bytes) = capture();
            let (stderr, stderr_bytes) = capture();
            let app = CliApp {
                process: snapshot(args, Ok(PathBuf::from(".")), true),
                context: execution(io::empty(), stdout, stderr),
            };
            assert_eq!(app.execute(), ExitCode::from(2), "{args:?}");
            assert!(bytes(&stdout_bytes).is_empty(), "{args:?}");
            let stderr = bytes(&stderr_bytes);
            assert!(
                stderr.contains(&format!("`{flag}` was removed"))
                    && stderr.contains("--resource-limit max_source_bytes=BYTES"),
                "{args:?}: {stderr}"
            );
        }
    }

    #[test]
    fn encoding_budget_migration_suggests_jobs_only_where_supported() {
        for (command, accepts_encoding, accepts_jobs) in [
            ("parse", false, false),
            ("capabilities", false, false),
            #[cfg(feature = "analysis")]
            ("lint", false, false),
            #[cfg(feature = "fixes")]
            ("fix", false, false),
            #[cfg(feature = "rustdoc")]
            ("rustdoc", false, false),
            #[cfg(feature = "shell-completions")]
            ("completion", false, false),
            #[cfg(any(feature = "svg", feature = "ascii"))]
            ("theme", false, false),
            #[cfg(any(feature = "svg", feature = "ascii"))]
            ("render", true, false),
            #[cfg(feature = "markdown")]
            ("batch", true, cfg!(feature = "parallel-markdown")),
            #[cfg(feature = "svg")]
            ("mmdc", true, cfg!(feature = "parallel-markdown")),
        ] {
            for flag in [
                "--encoding-parallel-budget-mib",
                "--encoding-memory-budget-mib",
            ] {
                let args = ["merman-cli", command, flag, "4"].map(OsString::from);
                let stderr = parse_cli(&args, false).unwrap_err().to_string();
                assert!(
                    stderr.contains(&format!("`{flag}` was removed")),
                    "{stderr}"
                );
                assert_eq!(
                    stderr.contains("max_scheduling_weight_bytes=BYTES"),
                    accepts_encoding,
                    "{stderr}"
                );
                if !accepts_encoding {
                    assert!(stderr.contains(&format!("not `{command}`")), "{stderr}");
                }
                assert_eq!(
                    stderr.contains("`--jobs`"),
                    accepts_jobs,
                    "{command}: {stderr}"
                );
            }
        }
    }

    #[test]
    fn superseded_resource_spelling_after_double_dash_is_a_literal_input() {
        let args = ["merman-cli", "parse", "--", "--max-source-bytes"].map(OsString::from);
        let cli = parse_cli(&args, true).unwrap();
        assert!(matches!(
            cli.command,
            RawCommand::Parse(args)
                if args.input.as_deref() == Some(std::path::Path::new("--max-source-bytes"))
        ));
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn expired_deadline_reports_the_failure_that_determined_the_exit_code() {
        let (stderr, stderr_bytes) = capture();
        let error = CliError::ChartFailures(vec![
            CliError::NoDiagram,
            CliError::Io(io::Error::other("chart write failed")),
            CliError::InvalidInput("incompatible chart settings".to_owned()),
        ]);
        let control = merman::OperationControl::new().with_deadline(std::time::Duration::ZERO);

        let status =
            report_error_with_control(error, &stderr, ErrorOutputMode::Human, Some(&control));

        assert_eq!(status, ExitCode::from(3));
        assert_eq!(
            bytes(&stderr_bytes),
            "I/O error: chart write failed\n2 additional failure(s) omitted (deadline_exceeded)\n"
        );
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn deadline_during_reporting_keeps_the_primary_diagnostic_and_counts_remaining_failures() {
        struct ExpireOnWrite {
            writer: CaptureWriter,
            control: Option<merman::OperationControl>,
        }

        impl Write for ExpireOnWrite {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if let Some(control) = self.control.take() {
                    assert!(control.set_deadline(std::time::Duration::ZERO));
                }
                self.writer.write(bytes)
            }

            fn flush(&mut self) -> io::Result<()> {
                self.writer.flush()
            }
        }

        for (first_error, expected) in [
            (
                CliError::NoDiagram,
                "No Mermaid diagram detected\nI/O error: chart write failed\n1 additional failure(s) omitted (deadline_exceeded)\n",
            ),
            (
                CliError::Io(io::Error::other("first chart write failed")),
                "I/O error: first chart write failed\n2 additional failure(s) omitted (deadline_exceeded)\n",
            ),
        ] {
            let buffer = Arc::new(Mutex::new(Vec::new()));
            let control = merman::OperationControl::new();
            let stderr = SharedWriter::new(ExpireOnWrite {
                writer: CaptureWriter(Arc::clone(&buffer)),
                control: Some(control.clone()),
            });
            let error = CliError::ChartFailures(vec![
                first_error,
                CliError::InvalidInput("incompatible chart settings".to_owned()),
                CliError::Io(io::Error::other("chart write failed")),
            ]);
            let status =
                report_error_with_control(error, &stderr, ErrorOutputMode::Human, Some(&control));

            assert_eq!(status, ExitCode::from(3));
            assert_eq!(bytes(&buffer), expected);
        }
    }

    #[cfg(feature = "svg")]
    #[test]
    fn root_mmdc_options_do_not_wait_for_implicit_terminal_input() {
        for args in [&["--theme", "dark"][..], &["-q"], &["--format", "svg"]] {
            let reads = Arc::new(AtomicUsize::new(0));
            let (stdout, stdout_bytes) = capture();
            let (stderr, stderr_bytes) = capture();
            let app = CliApp {
                process: snapshot(args, Ok(PathBuf::from(".")), true),
                context: execution(
                    CountingReader {
                        reads: Arc::clone(&reads),
                        source: Cursor::new(Vec::new()),
                    },
                    stdout,
                    stderr,
                ),
            };
            assert_eq!(app.execute(), ExitCode::from(2), "{args:?}");
            assert_eq!(reads.load(Ordering::SeqCst), 0, "{args:?}");
            assert!(bytes(&stdout_bytes).is_empty(), "{args:?}");
            assert!(
                bytes(&stderr_bytes).contains("require `-i INPUT`"),
                "{args:?}"
            );
        }
        for (args, terminal) in [
            (&["merman-cli", "-q"][..], false),
            (&["merman-cli", "-q", "-i", "-"][..], true),
            (&["merman-cli", "mmdc", "-q"][..], true),
        ] {
            let args: Vec<_> = args.iter().copied().map(OsString::from).collect();
            assert!(matches!(
                parse_cli(&args, terminal).unwrap().command,
                RawCommand::Mmdc(_)
            ));
        }
    }

    #[test]
    fn piped_input_and_payload_use_the_injected_streams() {
        let (stdout, stdout_bytes) = capture();
        let (stderr, stderr_bytes) = capture();
        let app = CliApp {
            process: snapshot(&["detect"], Ok(PathBuf::from(".")), false),
            context: execution(
                Cursor::new(b"flowchart LR\nA-->B\n".to_vec()),
                stdout,
                stderr,
            ),
        };

        assert_eq!(app.execute(), ExitCode::SUCCESS);
        assert_eq!(bytes(&stdout_bytes), "flowchart-v2\n");
        assert!(bytes(&stderr_bytes).is_empty());
    }

    #[test]
    fn injected_working_directory_anchors_relative_input_acquisition() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(
            directory.path().join("injected-cwd.mmd"),
            "flowchart LR\nA-->B\n",
        )
        .unwrap();
        let (stdout, stdout_bytes) = capture();
        let (stderr, stderr_bytes) = capture();
        let app = CliApp {
            process: snapshot(
                &["detect", "injected-cwd.mmd"],
                Ok(directory.path().to_path_buf()),
                true,
            ),
            context: execution(io::empty(), stdout, stderr),
        };

        assert_eq!(app.execute(), ExitCode::SUCCESS);
        assert_eq!(bytes(&stdout_bytes), "flowchart-v2\n");
        assert!(bytes(&stderr_bytes).is_empty());
    }

    #[test]
    fn injected_help_and_usage_stream_failures_are_operational() {
        let (stderr, _) = capture();
        let help = CliApp {
            process: snapshot(&["--help"], Ok(PathBuf::from(".")), true),
            context: execution(io::empty(), SharedWriter::new(FailingWriter), stderr),
        };
        assert_eq!(help.execute(), ExitCode::from(3));

        let (stdout, _) = capture();
        let usage = CliApp {
            process: snapshot(&["--not-a-command"], Ok(PathBuf::from(".")), true),
            context: execution(io::empty(), stdout, SharedWriter::new(FailingWriter)),
        };
        assert_eq!(usage.execute(), ExitCode::from(3));
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    #[test]
    fn terminal_missing_input_stops_before_acquisition_or_publication() {
        let reads = Arc::new(AtomicUsize::new(0));
        let publication_calls = Arc::new(AtomicUsize::new(0));
        let (stdout, stdout_bytes) = capture();
        let (stderr, stderr_bytes) = capture();
        let app = CliApp {
            process: snapshot(&["render"], Ok(PathBuf::from(".")), true),
            context: execution_with_publication(
                CountingReader {
                    reads: Arc::clone(&reads),
                    source: Cursor::new(b"flowchart LR\nA-->B\n".to_vec()),
                },
                stdout,
                stderr,
                Box::new(RejectingPublication {
                    calls: Arc::clone(&publication_calls),
                }),
            ),
        };

        assert_eq!(app.execute(), ExitCode::from(2));
        assert_eq!(reads.load(Ordering::SeqCst), 0);
        assert_eq!(publication_calls.load(Ordering::SeqCst), 0);
        assert!(bytes(&stdout_bytes).is_empty());
        let stderr = bytes(&stderr_bytes);
        assert!(
            stderr.contains("Usage:") && stderr.contains("render"),
            "{stderr}"
        );
    }

    #[cfg(feature = "svg")]
    #[test]
    fn missing_theme_check_input_prints_the_full_command_path() {
        let (stdout, stdout_bytes) = capture();
        let (stderr, stderr_bytes) = capture();
        let app = CliApp {
            process: snapshot(&["theme", "check"], Ok(PathBuf::from(".")), true),
            context: execution(io::empty(), stdout, stderr),
        };
        assert_eq!(app.execute(), ExitCode::from(2));
        assert!(bytes(&stdout_bytes).is_empty());
        let stderr = bytes(&stderr_bytes);
        assert!(
            stderr.contains("Usage: merman-cli theme check "),
            "{stderr}"
        );
        assert!(
            stderr.contains("no input was provided to `theme check`"),
            "{stderr}"
        );
    }

    #[test]
    fn unavailable_working_directory_is_ignored_only_for_path_free_commands() {
        let (stdout, stdout_bytes) = capture();
        let (stderr, stderr_bytes) = capture();
        let app = CliApp {
            process: snapshot(
                &["capabilities", "--json"],
                Err(io::Error::new(io::ErrorKind::NotFound, "cwd unavailable")),
                true,
            ),
            context: execution(io::empty(), stdout, stderr),
        };
        assert_eq!(app.execute(), ExitCode::SUCCESS);
        let capabilities = bytes(&stdout_bytes);
        assert!(capabilities.contains("\"schema_version\": 2"));
        assert_eq!(
            capabilities.contains("\"layout_fit_width\": true"),
            cfg!(all(
                feature = "svg",
                any(feature = "layout-shoal", feature = "diagram-kanban")
            ))
        );
        assert_eq!(
            capabilities.contains("\"preview_layout_frame\""),
            cfg!(feature = "layout-shoal")
        );
        assert!(bytes(&stderr_bytes).is_empty());

        let (stdout, _) = capture();
        let (stderr, stderr_bytes) = capture();
        let app = CliApp {
            process: snapshot(
                &["detect", "-"],
                Err(io::Error::new(io::ErrorKind::NotFound, "cwd unavailable")),
                false,
            ),
            context: execution(
                Cursor::new(b"flowchart LR\nA-->B\n".to_vec()),
                stdout,
                stderr,
            ),
        };
        assert_eq!(app.execute(), ExitCode::from(3));
        assert!(bytes(&stderr_bytes).contains("cwd unavailable"));
    }

    #[cfg(any(feature = "svg", feature = "ascii"))]
    #[test]
    fn render_short_help_lists_common_options_and_examples() {
        fn has_flag(help: &str, flag: &str) -> bool {
            help.lines().map(str::trim_start).any(|line| {
                line.starts_with('-') && line.split_whitespace().take(2).any(|word| word == flag)
            })
        }

        let help = |flag| {
            let error = cli_command_base()
                .try_get_matches_from(["merman-cli", "render", flag])
                .unwrap_err();
            assert_eq!(error.kind(), ErrorKind::DisplayHelp);
            error.to_string()
        };
        let short = help("-h");
        let long = help("--help");
        assert!(short.contains("[INPUT]"));
        assert!(long.contains("EXAMPLES:\n") && long.contains("merman-cli render -"));
        assert_eq!(
            short.split_once("EXAMPLES:\n").unwrap().1.lines().count(),
            3
        );

        let svg = cfg!(feature = "svg");
        let raster = cfg!(any(feature = "png", feature = "jpeg"));
        let outlines = cfg!(feature = "outlined-svg");
        for (flag, enabled) in [
            ("--output", true),
            ("--format", true),
            ("--input-kind", raster || cfg!(feature = "pdf")),
            ("--theme", true),
            ("--appearance", true),
            ("--background", svg),
            ("--svg-pipeline", svg),
            ("--svg-outlines", outlines),
            ("--native-math-fallback", svg),
            ("--scale", raster),
            ("--width", svg),
            ("--height", svg),
            ("--quiet", true),
        ] {
            assert_eq!(has_flag(&short, flag), enabled, "{flag}\n{short}");
        }
        for (flag, enabled) in [
            ("--config-file", true),
            ("--theme-precedence", true),
            ("--math-renderer", svg),
            ("--font-measurement", cfg!(feature = "native-fonts")),
            ("--font-system", cfg!(feature = "native-fonts")),
            (
                "--fit-width",
                svg && cfg!(any(feature = "layout-shoal", feature = "diagram-kanban")),
            ),
            ("--preview-frame-in", cfg!(feature = "layout-shoal")),
            ("--preview-frame-out", cfg!(feature = "layout-shoal")),
        ] {
            assert!(!has_flag(&short, flag), "{flag}\n{short}");
            assert_eq!(has_flag(&long, flag), enabled, "{flag}\n{long}");
        }
    }

    #[cfg(all(
        feature = "svg",
        any(feature = "layout-shoal", feature = "diagram-kanban")
    ))]
    fn native_render_from_stdin(
        cwd: &std::path::Path,
        input: &str,
        extra: &[&str],
    ) -> (ExitCode, String, String) {
        let (stdout, stdout_bytes) = capture();
        let (stderr, stderr_bytes) = capture();
        let mut args = vec!["render", "--quiet", "-"];
        args.extend_from_slice(extra);
        let code = CliApp {
            process: snapshot(&args, Ok(cwd.to_path_buf()), false),
            context: execution(Cursor::new(input.as_bytes().to_vec()), stdout, stderr),
        }
        .execute();
        (code, bytes(&stdout_bytes), bytes(&stderr_bytes))
    }

    #[cfg(all(
        feature = "svg",
        any(feature = "layout-shoal", feature = "diagram-kanban")
    ))]
    #[test]
    fn native_fit_width_requires_a_positive_finite_target() {
        let dir = tempfile::tempdir().unwrap();
        let help = native_render_from_stdin(dir.path(), "", &["--help"]);
        assert_eq!(help.0, ExitCode::SUCCESS, "{}", help.2);
        assert!(help.1.contains("--fit-width"), "{}", help.1);
        let missing = native_render_from_stdin(dir.path(), "", &["--fit-width"]);
        assert_eq!(missing.0, ExitCode::from(2));
        assert!(missing.2.contains("--width"), "{}", missing.2);
        for invalid in ["0", "-1", "NaN", "inf", "1e309", "500px"] {
            let result = native_render_from_stdin(
                dir.path(),
                "",
                &["--fit-width", &format!("--width={invalid}")],
            );
            assert_eq!(result.0, ExitCode::from(2), "{invalid}: {}", result.2);
            assert!(result.1.is_empty());
            assert!(
                result.2.contains("expected a positive number"),
                "{}",
                result.2
            );
        }
    }

    #[cfg(all(
        feature = "svg",
        feature = "ascii",
        any(feature = "layout-shoal", feature = "diagram-kanban")
    ))]
    #[test]
    fn native_fit_width_rejects_text_output() {
        let dir = tempfile::tempdir().unwrap();
        for format in ["ascii", "unicode"] {
            let result = native_render_from_stdin(
                dir.path(),
                "flowchart TB\nA --> B\n",
                &["--format", format, "--fit-width", "--width", "640"],
            );
            assert_eq!(result.0, ExitCode::from(2));
            assert!(result.1.is_empty());
            assert!(
                result.2.contains("--fit-width requires SVG-based output"),
                "{}",
                result.2
            );
        }
    }

    #[cfg(all(
        feature = "png",
        any(feature = "layout-shoal", feature = "diagram-kanban")
    ))]
    #[test]
    fn native_fit_width_rejects_raw_svg_input() {
        let dir = tempfile::tempdir().unwrap();
        let result = native_render_from_stdin(
            dir.path(),
            "<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
            &[
                "--input-kind",
                "svg",
                "--format",
                "png",
                "--fit-width",
                "--width",
                "640",
            ],
        );
        assert_eq!(result.0, ExitCode::from(2));
        assert!(result.1.is_empty());
        assert!(
            result.2.contains("--fit-width requires Mermaid input"),
            "{}",
            result.2
        );
    }

    #[cfg(any(
        all(feature = "diagram-flowchart", feature = "layout-shoal"),
        all(feature = "svg", feature = "diagram-kanban")
    ))]
    fn assert_native_fit_width_narrows_svg(source: &str, width: &str) {
        fn view_box_width(svg: &str) -> f64 {
            svg.split_once("viewBox=\"")
                .unwrap()
                .1
                .split('"')
                .next()
                .unwrap()
                .split_whitespace()
                .nth(2)
                .unwrap()
                .parse()
                .unwrap()
        }

        let dir = tempfile::tempdir().unwrap();
        let normal = native_render_from_stdin(dir.path(), source, &[]);
        let width_alone = native_render_from_stdin(dir.path(), source, &["--width", width]);
        let adapted =
            native_render_from_stdin(dir.path(), source, &["--fit-width", "--width", width]);
        for result in [&normal, &width_alone, &adapted] {
            assert_eq!(result.0, ExitCode::SUCCESS, "{}", result.2);
        }
        assert_eq!(normal.1, width_alone.1);
        assert!(view_box_width(&adapted.1) < view_box_width(&normal.1));
    }

    #[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
    #[test]
    fn native_fit_width_changes_shoal_placement() {
        let source =
            "---\nconfig:\n  layout: shoal\n---\nflowchart LR\nA --> B --> C --> D --> E --> F\n";
        assert_native_fit_width_narrows_svg(source, "225.5");
        let dir = tempfile::tempdir().unwrap();
        let source = "flowchart LR\nA --> B\n";
        let natural = native_render_from_stdin(dir.path(), source, &["--width", "225.5"]);
        let legacy =
            native_render_from_stdin(dir.path(), source, &["--fit-width", "--width", "225.5"]);
        assert_eq!(natural.0, ExitCode::SUCCESS, "{}", natural.2);
        assert_eq!(legacy, natural);
    }

    #[cfg(all(feature = "svg", feature = "diagram-kanban"))]
    #[test]
    fn native_fit_width_wraps_kanban_columns() {
        let source = "kanban\n  todo[Todo]\n    a[First]\n  doing[Doing]\n    b[Second]\n  done[Done]\n    c[Third]\n";
        assert_native_fit_width_narrows_svg(source, "425");
    }

    #[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
    #[test]
    fn preview_layout_frame_round_trips_in_separate_files() {
        let dir = tempfile::tempdir().unwrap();
        let source = "---\nconfig:\n  layout: shoal\n---\nflowchart LR\nA --> B\nA --> C\n";
        let expected = native_render_from_stdin(dir.path(), source, &[]);
        assert_eq!(expected.0, ExitCode::SUCCESS, "{}", expected.2);
        let capture =
            native_render_from_stdin(dir.path(), source, &["--preview-frame-out", "first.json"]);
        assert_eq!(capture.0, ExitCode::SUCCESS, "{}", capture.2);
        assert_eq!(capture.1, expected.1);
        let first_path = dir.path().join("first.json");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;

            let mode = std::fs::metadata(&first_path).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0);
        }
        let first = std::fs::read(first_path).unwrap();
        serde_json::from_slice::<merman::svg::ShoalLayoutFrame>(&first).unwrap();

        let replay = native_render_from_stdin(
            dir.path(),
            &source.replace("A --> C", "A --> D"),
            &[
                "--preview-frame-in",
                "first.json",
                "--preview-frame-out",
                "next.json",
            ],
        );
        assert_eq!(replay.0, ExitCode::SUCCESS, "{}", replay.2);
        assert!(replay.1.contains("<svg"));
        let next = std::fs::read(dir.path().join("next.json")).unwrap();
        serde_json::from_slice::<merman::svg::ShoalLayoutFrame>(&next).unwrap();
        assert_ne!(first, next);
        assert_eq!(std::fs::read(dir.path().join("first.json")).unwrap(), first);
    }

    #[cfg(all(feature = "diagram-flowchart", feature = "layout-shoal"))]
    #[test]
    fn preview_layout_frame_keeps_cold_rendering_and_publication_isolated() {
        let dir = tempfile::tempdir().unwrap();
        let source = "flowchart LR\nA --> B\n";
        std::fs::write(dir.path().join("stale.json"), b"{old frame").unwrap();
        let malformed = native_render_from_stdin(
            dir.path(),
            source,
            &[
                "--preview-frame-in",
                "stale.json",
                "--preview-frame-out",
                "next.json",
            ],
        );
        assert_ne!(malformed.0, ExitCode::SUCCESS);
        assert!(malformed.1.is_empty());
        assert!(malformed.2.contains("invalid preview layout frame JSON"));
        assert!(!dir.path().join("next.json").exists());
        let cold =
            native_render_from_stdin(dir.path(), source, &["--preview-frame-out", "next.json"]);
        assert_eq!(cold.0, ExitCode::SUCCESS, "{}", cold.2);
        assert!(cold.1.contains("<svg"));
        assert!(!dir.path().join("next.json").exists());
        let conflict = native_render_from_stdin(
            dir.path(),
            source,
            &["--output", "same.svg", "--preview-frame-out", "same.svg"],
        );
        assert_ne!(conflict.0, ExitCode::SUCCESS);
        assert!(
            conflict.2.contains("choose a separate file"),
            "{}",
            conflict.2
        );
        assert!(!dir.path().join("same.svg").exists());
        let invalid = native_render_from_stdin(
            dir.path(),
            "not a diagram",
            &["--preview-frame-out", "failed.json"],
        );
        assert_ne!(invalid.0, ExitCode::SUCCESS);
        assert!(!dir.path().join("failed.json").exists());
        std::fs::File::create(dir.path().join("large.json"))
            .unwrap()
            .set_len(crate::render::preview_frame::MAX_BYTES as u64 + 1)
            .unwrap();
        let oversized =
            native_render_from_stdin(dir.path(), source, &["--preview-frame-in", "large.json"]);
        assert_ne!(oversized.0, ExitCode::SUCCESS);
        assert!(oversized.2.contains("max_preview_layout_frame_bytes"));
    }

    #[test]
    fn injected_broken_stdout_pipe_remains_successful() {
        let (stderr, stderr_bytes) = capture();
        let app = CliApp {
            process: snapshot(&["detect", "-"], Ok(PathBuf::from(".")), false),
            context: execution(
                Cursor::new(b"flowchart LR\nA-->B\n".to_vec()),
                SharedWriter::new(BrokenPipeWriter),
                stderr,
            ),
        };

        assert_eq!(app.execute(), ExitCode::SUCCESS);
        assert!(bytes(&stderr_bytes).is_empty());
    }

    #[cfg(feature = "network-icons")]
    #[test]
    fn injected_network_acquirer_drives_the_icon_workflow() {
        for (cancel, exit_status) in [
            (None, 0),
            (Some(merman::CancelReason::Requested), 130),
            (Some(merman::CancelReason::DeadlineExceeded), 1),
        ] {
            let network_calls = Arc::new(AtomicUsize::new(0));
            let (stdout, stdout_bytes) = capture();
            let (stderr, stderr_bytes) = capture();
            let context = execution(
                Cursor::new(
                    b"flowchart TD\nA@{ icon: \"test:rocket\", label: \"Rocket\" }\n".to_vec(),
                ),
                stdout,
                stderr,
            )
            .with_network(Box::new(FixtureNetwork {
                calls: Arc::clone(&network_calls),
                cancel,
            }));
            let app = CliApp {
                process: snapshot(
                    &[
                        "render",
                        "--format",
                        "svg",
                        "--allow-network",
                        "--icon-pack-source",
                        "test#https://example.com/icons.json",
                        "-",
                    ],
                    Ok(PathBuf::from(".")),
                    false,
                ),
                context,
            };

            assert_eq!(app.execute(), ExitCode::from(exit_status));
            assert_eq!(network_calls.load(Ordering::SeqCst), 1);
            let stdout = bytes(&stdout_bytes);
            let stderr = bytes(&stderr_bytes);
            if let Some(reason) = cancel {
                assert!(stdout.is_empty());
                assert!(
                    stderr.contains(&format!("operation cancelled during admission: {reason}"))
                );
            } else {
                assert!(stdout.contains("data-injected-network"));
                assert!(stderr.is_empty());
            }
        }
    }

    #[cfg(feature = "svg")]
    #[test]
    fn injected_publication_failure_is_operational_and_preserves_the_target() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("out.svg");
        let publication_calls = Arc::new(AtomicUsize::new(0));
        let (stdout, stdout_bytes) = capture();
        let (stderr, stderr_bytes) = capture();
        let app = CliApp {
            process: snapshot(
                &["render", "-", "--output", "out.svg"],
                Ok(directory.path().to_path_buf()),
                false,
            ),
            context: execution_with_publication(
                Cursor::new(b"flowchart LR\nA-->B\n".to_vec()),
                stdout,
                stderr,
                Box::new(RejectingPublication {
                    calls: Arc::clone(&publication_calls),
                }),
            ),
        };

        assert_eq!(app.execute(), ExitCode::from(3));
        assert_eq!(publication_calls.load(Ordering::SeqCst), 1);
        assert!(!target.exists());
        assert!(bytes(&stdout_bytes).is_empty());
        assert!(bytes(&stderr_bytes).contains("injected publication failure"));
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn interrupted_markdown_publication_recovers_and_publishes_on_the_first_retry() {
        for (strict, replace) in [(false, false), (false, true), (true, false)] {
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path();
            let output = root.join("generated");
            std::fs::create_dir(&output).unwrap();
            let source = root.join("README.md");
            let args: &[&str] = if strict {
                &["mmdc", "-i", "README.md", "-o", "generated/README.svg"]
            } else {
                &["batch", "README.md", "--output-dir", "generated"]
            };
            let commits = Arc::new(AtomicUsize::new(0));
            let run = |interrupt| {
                let (stdout, stdout_bytes) = capture();
                let (stderr, stderr_bytes) = capture();
                let backend: Box<dyn crate::output::PublicationBackend> = if interrupt {
                    Box::new(RejectingCommitPublication {
                        system: crate::output::SystemPublicationBackend,
                        commits: Arc::clone(&commits),
                    })
                } else {
                    Box::new(crate::output::SystemPublicationBackend)
                };
                let app = CliApp {
                    process: snapshot(args, Ok(root.to_path_buf()), false),
                    context: execution_with_publication(
                        Cursor::new(Vec::<u8>::new()),
                        stdout,
                        stderr,
                        backend,
                    ),
                };
                let status = app.execute();
                assert!(bytes(&stdout_bytes).is_empty());
                (status, bytes(&stderr_bytes))
            };
            let artifact = output.join("README-1.svg");
            let document = output.join("README.md");
            let transaction = output.join(".merman.transaction");
            if replace {
                std::fs::write(&source, "# Old\n\n```mermaid\nflowchart LR\nA-->Old\n```\n")
                    .unwrap();
                let (status, stderr) = run(false);
                assert_eq!(status, ExitCode::SUCCESS, "{stderr}");
            }
            let previous = std::fs::read(&artifact).ok();
            std::fs::write(&source, "# New\n\n```mermaid\nflowchart LR\nA-->New\n```\n").unwrap();

            let (status, stderr) = run(true);
            assert_eq!(status, ExitCode::from(3), "{stderr}");
            assert!(
                stderr.contains("injected transaction commit failure"),
                "{stderr}"
            );
            assert_eq!(commits.load(Ordering::SeqCst), 1);
            assert!(transaction.is_dir());
            let new_bytes = std::fs::read(&artifact).unwrap();
            assert_ne!(Some(&new_bytes), previous.as_ref());
            assert_eq!(document.is_file(), replace);

            let (status, stderr) = run(false);
            assert_eq!(status, ExitCode::SUCCESS, "{stderr}");
            assert_eq!(std::fs::read(&artifact).unwrap(), new_bytes);
            assert_eq!(document.is_file(), !strict);
            if !strict {
                assert!(
                    std::fs::read_to_string(&document)
                        .unwrap()
                        .starts_with("# New")
                );
            }
            assert!(!transaction.exists());
        }
    }
}
